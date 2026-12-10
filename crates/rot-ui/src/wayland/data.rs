use std::io::{Read, Write};

use sctk::data_device_manager::WritePipe;
use sctk::data_device_manager::data_device::DataDeviceHandler;
use sctk::data_device_manager::data_offer::{DataOfferHandler, DragOffer};
use sctk::data_device_manager::data_source::{DataSourceHandler, DragSource};
use sctk::primary_selection::device::PrimarySelectionDeviceHandler;
use sctk::primary_selection::selection::PrimarySelectionSourceHandler;
use sctk::reexports::calloop::PostAction;
use sctk::reexports::client::protocol::{
    wl_data_device,
    wl_data_device_manager::{self, DndAction},
    wl_data_source, wl_shm, wl_surface,
};
use sctk::reexports::client::{Connection, QueueHandle};
use sctk::reexports::protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
    zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
};
use smithay_client_toolkit as sctk;

use crate::clipboard::{ClipData, pick_mime};
use crate::widget::{DragAction, DragActions, DragIcon, DropInfo, Point, Request, WidgetId};

use super::State;
use super::win::WinId;

pub(super) const PASTE_LIMIT: usize = 64 << 20;
pub(super) const PASTE_TOO_LARGE: &str =
    "Paste failed: the clipboard content is larger than 64 MiB. Copy less and try again.";

pub(super) fn paste_accumulate(buf: &mut Vec<u8>, over: &mut bool, chunk: &[u8]) {
    if *over || buf.len() + chunk.len() > PASTE_LIMIT {
        *over = true;
        *buf = Vec::new();
    } else {
        buf.extend_from_slice(chunk);
    }
}

pub(super) struct DragOut {
    source: DragSource,
    data: ClipData,
    origin: WinId,
    widget: WidgetId,
    icon: wl_surface::WlSurface,
    _buffer: sctk::shm::slot::Buffer,
    _pool: sctk::shm::slot::SlotPool,
    action: Option<DragAction>,
}

impl Drop for DragOut {
    fn drop(&mut self) {
        self.icon.destroy();
    }
}

fn to_wl(a: DragActions) -> DndAction {
    let mut r = DndAction::empty();
    if a.copy {
        r |= DndAction::Copy;
    }
    if a.move_ {
        r |= DndAction::Move;
    }
    if a.ask {
        r |= DndAction::Ask;
    }
    r
}

fn from_wl(a: DndAction) -> Option<DragAction> {
    if a.contains(DndAction::Move) {
        Some(DragAction::Move)
    } else if a.contains(DndAction::Copy) {
        Some(DragAction::Copy)
    } else if a.contains(DndAction::Ask) {
        Some(DragAction::Ask)
    } else {
        None
    }
}

fn preferred_wl(a: DragAction) -> DndAction {
    match a {
        DragAction::Copy => DndAction::Copy,
        DragAction::Move => DndAction::Move,
        DragAction::Ask => DndAction::Ask,
    }
}

impl State {
    fn start_drag(
        &mut self,
        qh: &QueueHandle<State>,
        id: WinId,
        source: WidgetId,
        data: ClipData,
        actions: DragActions,
        icon: DragIcon,
    ) {
        if self.drag_out.is_some() {
            return;
        }
        let Some((origin, pixels, scale)) =
            self.idx(id).and_then(|i| self.win_mut(i)).and_then(|w| {
                let scale = w.scale().ceil().max(1.0);
                let px = w.ui.render_drag_icon(&icon, scale)?;
                Some((w.surf.wl().clone(), px, scale as i32))
            })
        else {
            return;
        };
        let (w, h) = (pixels.width as i32, pixels.height as i32);
        let Ok(mut pool) = sctk::shm::slot::SlotPool::new((w * h * 4) as usize, &self.shm) else {
            return;
        };
        let Ok((buffer, canvas)) = pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) else {
            return;
        };
        let n = canvas.len().min(pixels.bgra.len());
        if let (Some(d), Some(s)) = (canvas.get_mut(..n), pixels.bgra.get(..n)) {
            d.copy_from_slice(s);
        }
        let surface = self.compositor.create_surface(qh);
        surface.set_buffer_scale(scale);
        if buffer.attach_to(&surface).is_err() {
            surface.destroy();
            return;
        }
        surface.damage_buffer(0, 0, w, h);
        let (Some(ddm), Some(dev)) = (&self.ddm, &self.data_device) else {
            surface.destroy();
            return;
        };
        let src = ddm.create_drag_and_drop_source(qh, data.mimes(), to_wl(actions));
        src.start_drag(dev, &origin, Some(&surface), self.serial);
        surface.commit();
        self.drag_out = Some(DragOut {
            source: src,
            data,
            origin: id,
            widget: source,
            icon: surface,
            _buffer: buffer,
            _pool: pool,
            action: None,
        });
    }

    fn drag_finished(&mut self, finished: bool) {
        let Some(out) = self.drag_out.take() else {
            return;
        };
        let action = finished.then_some(out.action).flatten();
        if let Some(win) = self.idx(out.origin).and_then(|i| self.win_mut(i)) {
            win.ui.drag_ended(out.widget, action);
        }
    }

    pub(super) fn request(&mut self, qh: &QueueHandle<State>, id: WinId, r: Request) {
        match r {
            Request::StartDrag {
                source,
                data,
                actions,
                icon,
            } => self.start_drag(qh, id, source, data, actions, icon),
            Request::SetClipboard(d) => {
                let (Some(ddm), Some(dev)) = (&self.ddm, &self.data_device) else {
                    return;
                };
                let src = ddm.create_copy_paste_source(qh, d.mimes());
                src.set_selection(dev, self.serial);
                self.copy_source = Some(src);
                self.clipboard = d;
            }
            Request::ClearClipboardIf(d) => {
                if self.copy_source.is_some() && self.clipboard == d {
                    if let Some(dev) = &self.data_device {
                        dev.unset_selection(self.serial);
                    }
                    self.copy_source = None;
                    self.clipboard = ClipData::new();
                }
            }
            Request::SetPrimary(d) => {
                let (Some(psm), Some(dev)) = (&self.psm, &self.primary_device) else {
                    return;
                };
                let src = psm.create_selection_source(qh, d.mimes());
                src.set_selection(dev, self.serial);
                self.primary_source = Some(src);
                self.primary = d;
            }
            Request::Paste { target, primary } => {
                self.paste(id, target, primary, crate::clipboard::text_mimes(), true);
            }
            Request::PasteAs {
                target,
                primary,
                mimes,
            } => self.paste(id, target, primary, mimes, false),
        }
    }

    pub(super) fn paste(
        &mut self,
        id: WinId,
        target: WidgetId,
        primary: bool,
        wanted: Vec<String>,
        as_text: bool,
    ) {
        let own = if primary {
            self.primary_source.is_some().then_some(&self.primary)
        } else {
            self.copy_source.is_some().then_some(&self.clipboard)
        };
        if let Some(own) = own {
            let offered: Vec<String> = own.mimes().map(str::to_string).collect();
            if let Some(m) = pick_mime(&wanted, &offered)
                && let Some(mut data) = own.produce(m)
            {
                let m = m.to_string();
                self.pasted(id, target, m, std::mem::take(&mut *data), as_text);
            }
            return;
        }
        let pick = |offered: &[String]| pick_mime(&wanted, offered).map(str::to_string);
        let got = if primary {
            self.primary_device
                .as_ref()
                .and_then(|d| d.data().selection_offer())
                .and_then(|o| {
                    let m = o.with_mime_types(pick)?;
                    o.receive(m.clone()).ok().map(|p| (m, p))
                })
        } else {
            self.data_device
                .as_ref()
                .and_then(|d| d.data().selection_offer())
                .and_then(|o| {
                    let m = o.with_mime_types(pick)?;
                    o.receive(m.clone()).ok().map(|p| (m, p))
                })
        };
        let Some((mime, pipe)) = got else { return };
        let mut buf = Vec::new();
        let mut over = false;
        let res = self
            .handle
            .insert_source(pipe, move |_, file, st: &mut State| {
                let mut chunk = [0u8; 16384];
                let f: &std::fs::File = file;
                match (&*f).read(&mut chunk) {
                    Ok(0) | Err(_) => {
                        if over {
                            st.paste_too_large(id, target);
                        } else {
                            st.pasted(id, target, mime.clone(), std::mem::take(&mut buf), as_text);
                        }
                        PostAction::Remove
                    }
                    Ok(n) => {
                        paste_accumulate(&mut buf, &mut over, chunk.get(..n).unwrap_or_default());
                        PostAction::Continue
                    }
                }
            });
        if let Err(e) = res {
            eprintln!("rot-ui: reading the clipboard: {e}");
        }
    }

    pub(super) fn paste_too_large(&mut self, id: WinId, target: WidgetId) {
        eprintln!("rot-ui: the clipboard content is larger than 64 MiB; paste refused");
        let Some(win) = self.idx(id).and_then(|i| self.win_mut(i)) else {
            return;
        };
        win.ui.paste_failed(target, PASTE_TOO_LARGE.to_string());
    }

    pub(super) fn pasted(
        &mut self,
        id: WinId,
        target: WidgetId,
        mime: String,
        data: Vec<u8>,
        as_text: bool,
    ) {
        let Some(win) = self.idx(id).and_then(|i| self.win_mut(i)) else {
            return;
        };
        if as_text {
            win.ui
                .paste(target, String::from_utf8_lossy(&data).into_owned());
        } else {
            win.ui.paste_data(target, mime, data);
        }
    }
}

pub(super) struct Drag {
    pub(super) win: WinId,
    offered: Vec<String>,
    target: Option<(WidgetId, String)>,
    at: Point,
    action: Option<DragAction>,
}

impl State {
    fn drag_at(&mut self, win: WinId, offered: Vec<String>, x: f64, y: f64) {
        let at = Point::new(x as f32, y as f32);
        let found = self
            .idx(win)
            .and_then(|i| self.win_mut(i))
            .map(|w| w.ui.drop_target(at.x, at.y, &offered));
        let Some(found) = found else {
            self.drag = None;
            return;
        };
        let action = self
            .data_device
            .as_ref()
            .and_then(|d| d.data().drag_offer())
            .and_then(|off| {
                let mime = found.as_ref().map(|t| t.mime.clone());
                off.accept_mime_type(off.serial, mime);
                let t = found.as_ref()?;
                off.set_actions(to_wl(t.actions), preferred_wl(t.preferred));
                from_wl(off.selected_action)
            });
        let action = action.or_else(|| self.drag.as_ref().and_then(|d| d.action));
        if let Some(w) = self.idx(win).and_then(|i| self.win_mut(i)) {
            w.ui.drag_hover(
                found
                    .as_ref()
                    .map(|t| (t.id, at, action.unwrap_or(t.preferred))),
            );
        }
        self.drag = Some(Drag {
            win,
            offered,
            target: found.map(|t| (t.id, t.mime)),
            at,
            action,
        });
    }

    fn drop_now(&mut self) {
        let Some(drag) = self.drag.take() else { return };
        let Some(off) = self
            .data_device
            .as_ref()
            .and_then(|d| d.data().drag_offer())
        else {
            return;
        };
        let Some((target, mime)) = drag.target else {
            off.destroy();
            return;
        };
        let info = DropInfo {
            at: drag.at,
            action: from_wl(off.selected_action)
                .or(drag.action)
                .unwrap_or(DragAction::Copy),
        };
        let pipe = match off.receive(mime.clone()) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("rot-ui: reading the dropped data: {e}");
                off.destroy();
                return;
            }
        };
        let (win, mut buf, mut over) = (drag.win, Vec::new(), false);
        let res = self
            .handle
            .insert_source(pipe, move |_, file, st: &mut State| {
                let mut chunk = [0u8; 16384];
                let f: &std::fs::File = file;
                match (&*f).read(&mut chunk) {
                    Ok(0) | Err(_) => {
                        off.finish();
                        off.destroy();
                        if over {
                            eprintln!("rot-ui: the dropped data is larger than 64 MiB; refused");
                        } else if let Some(w) = st.idx(win).and_then(|i| st.win_mut(i)) {
                            let data = ClipData::new().with_bytes(&mime, std::mem::take(&mut buf));
                            w.ui.dropped(target, data, info);
                        }
                        PostAction::Remove
                    }
                    Ok(n) => {
                        paste_accumulate(&mut buf, &mut over, chunk.get(..n).unwrap_or_default());
                        PostAction::Continue
                    }
                }
            });
        if let Err(e) = res {
            eprintln!("rot-ui: reading the dropped data: {e}");
        }
    }
}

impl DataDeviceHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        dev: &wl_data_device::WlDataDevice,
        x: f64,
        y: f64,
        surface: &wl_surface::WlSurface,
    ) {
        let Some(win) = self.win_at(surface).and_then(|i| self.win(i)).map(|w| w.id) else {
            return;
        };
        let offered = self
            .data_device
            .as_ref()
            .filter(|d| d.inner() == dev)
            .and_then(|d| d.data().drag_offer())
            .map(|o| o.with_mime_types(<[String]>::to_vec))
            .unwrap_or_default();
        self.drag_at(win, offered, x, y);
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice) {
        if let Some(d) = self.drag.take()
            && let Some(w) = self.idx(d.win).and_then(|i| self.win_mut(i))
        {
            w.ui.drag_hover(None);
        }
    }
    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
        x: f64,
        y: f64,
    ) {
        if let Some(d) = self.drag.take() {
            self.drag_at(d.win, d.offered, x, y);
        }
    }
    fn selection(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
    ) {
    }
    fn drop_performed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
    ) {
        self.drop_now();
    }
}

impl DataOfferHandler for State {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: wl_data_device_manager::DndAction,
    ) {
    }
    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        a: wl_data_device_manager::DndAction,
    ) {
        if let Some(d) = &mut self.drag {
            d.action = from_wl(a);
        }
    }
}

pub(super) fn send(data: &ClipData, mime: &str, mut pipe: WritePipe) {
    let Some(f) = data.producer(mime) else { return };
    std::thread::spawn(move || {
        let _ = pipe.write_all(&f());
    });
}

impl DataSourceHandler for State {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
        _: Option<String>,
    ) {
    }
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        src: &wl_data_source::WlDataSource,
        mime: String,
        fd: WritePipe,
    ) {
        match &self.drag_out {
            Some(o) if o.source.inner() == src => send(&o.data, &mime, fd),
            _ => send(&self.clipboard, &mime, fd),
        }
    }
    fn cancelled(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        s: &wl_data_source::WlDataSource,
    ) {
        if self.copy_source.as_ref().is_some_and(|c| c.inner() == s) {
            self.copy_source = None;
        }
        if self
            .drag_out
            .as_ref()
            .is_some_and(|o| o.source.inner() == s)
        {
            self.drag_finished(false);
        }
    }

    fn dnd_dropped(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
    ) {
    }
    fn dnd_finished(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
    ) {
        self.drag_finished(true);
    }
    fn action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        s: &wl_data_source::WlDataSource,
        a: wl_data_device_manager::DndAction,
    ) {
        if let Some(o) = self.drag_out.as_mut().filter(|o| o.source.inner() == s) {
            o.action = from_wl(a);
        }
    }
}

impl PrimarySelectionDeviceHandler for State {
    fn selection(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpPrimarySelectionDeviceV1,
    ) {
    }
}

impl PrimarySelectionSourceHandler for State {
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpPrimarySelectionSourceV1,
        mime: String,
        fd: WritePipe,
    ) {
        send(&self.primary, &mime, fd);
    }
    fn cancelled(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        s: &ZwpPrimarySelectionSourceV1,
    ) {
        if self.primary_source.as_ref().is_some_and(|c| c.inner() == s) {
            self.primary_source = None;
        }
    }
}
