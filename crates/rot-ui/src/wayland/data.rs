//! Clipboard and primary selection: sources, offers and pastes.

use std::io::{Read, Write};

use sctk::data_device_manager::WritePipe;
use sctk::data_device_manager::data_device::DataDeviceHandler;
use sctk::data_device_manager::data_offer::{DataOfferHandler, DragOffer};
use sctk::data_device_manager::data_source::DataSourceHandler;
use sctk::primary_selection::device::PrimarySelectionDeviceHandler;
use sctk::primary_selection::selection::PrimarySelectionSourceHandler;
use sctk::reexports::calloop::PostAction;
use sctk::reexports::client::protocol::{
    wl_data_device,
    wl_data_device_manager::{self, DndAction},
    wl_data_source, wl_surface,
};
use sctk::reexports::client::{Connection, QueueHandle};
use sctk::reexports::protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
    zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
};
use smithay_client_toolkit as sctk;

use crate::clipboard::{ClipData, pick_mime};
use crate::widget::{Request, WidgetId};

use super::State;
use super::win::WinId;

/// Largest clipboard payload accepted by a paste.
pub(super) const PASTE_LIMIT: usize = 64 << 20;
pub(super) const PASTE_TOO_LARGE: &str =
    "Paste failed: the clipboard content is larger than 64 MiB. Copy less and try again.";

/// Add a chunk of a pasted payload; past [`PASTE_LIMIT`] the data is
/// dropped and `over` set, so the paste ends in an error, not a truncation.
pub(super) fn paste_accumulate(buf: &mut Vec<u8>, over: &mut bool, chunk: &[u8]) {
    if *over || buf.len() + chunk.len() > PASTE_LIMIT {
        *over = true;
        *buf = Vec::new();
    } else {
        buf.extend_from_slice(chunk);
    }
}

impl State {
    /// Clipboard and selection requests of window `id`.
    pub(super) fn request(&mut self, qh: &QueueHandle<State>, id: WinId, r: Request) {
        match r {
            Request::SetClipboard(d) => {
                let (Some(ddm), Some(dev)) = (&self.ddm, &self.data_device) else {
                    return;
                };
                let src = ddm.create_copy_paste_source(qh, d.mimes());
                src.set_selection(dev, self.serial);
                self.copy_source = Some(src);
                self.clipboard = d;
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

    /// Read the best of `wanted` from the selection and deliver it to
    /// `target`: as text (`as_text`) or as typed data. The pipe is read as
    /// it becomes readable, so a slow source never blocks the UI.
    pub(super) fn paste(
        &mut self,
        id: WinId,
        target: WidgetId,
        primary: bool,
        wanted: Vec<String>,
        as_text: bool,
    ) {
        // Our own selection: no pipe round trip (and no deadlock).
        let own = if primary {
            self.primary_source.is_some().then_some(&self.primary)
        } else {
            self.copy_source.is_some().then_some(&self.clipboard)
        };
        if let Some(own) = own {
            let offered: Vec<String> = own.mimes().map(str::to_string).collect();
            if let Some(m) = pick_mime(&wanted, &offered)
                && let Some(data) = own.produce(m)
            {
                let m = m.to_string();
                self.pasted(id, target, m, data, as_text);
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
                        // Bounded: 64 MiB is plenty for a file list or text;
                        // more is an error, never a truncated delivery.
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

/// A drag over one of our surfaces: what it offers and which widget (and
/// type) would take it.
pub(super) struct Drag {
    pub(super) win: WinId,
    offered: Vec<String>,
    target: Option<(WidgetId, String)>,
}

impl State {
    /// The pointer of a drag is at `(x, y)` of window `win`: find the widget
    /// that would take the drop and tell the source whether it is accepted.
    fn drag_at(&mut self, win: WinId, offered: Vec<String>, x: f64, y: f64) {
        let Some(target) = self
            .idx(win)
            .and_then(|i| self.win_mut(i))
            .map(|w| w.ui.drop_target(x as f32, y as f32, &offered))
        else {
            self.drag = None;
            return;
        };
        if let Some(off) = self
            .data_device
            .as_ref()
            .and_then(|d| d.data().drag_offer())
        {
            let mime = target.as_ref().map(|t| t.1.clone());
            off.accept_mime_type(off.serial, mime.clone());
            if mime.is_some() {
                off.set_actions(DndAction::Copy, DndAction::Copy);
            }
        }
        self.drag = Some(Drag {
            win,
            offered,
            target,
        });
    }

    /// The drop: read the data the target asked for without blocking, then
    /// hand it to the widget ([`crate::Event::Dropped`]).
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
                            w.ui.dropped(target, data);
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
        self.drag = None;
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
        _: wl_data_device_manager::DndAction,
    ) {
    }
}

/// Produce `mime` and write it to the reader on a worker thread: the
/// producer may be slow and the reader may not read until it is ready.
pub(super) fn send(data: &ClipData, mime: &str, mut pipe: WritePipe) {
    let Some(f) = data.producer(mime) else { return };
    std::thread::spawn(move || {
        // A broken pipe (reader gone) is not an error for us.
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
        _: &wl_data_source::WlDataSource,
        mime: String,
        fd: WritePipe,
    ) {
        send(&self.clipboard, &mime, fd);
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
    }
    // ROT-GAP(ui-dnd): no drag source: widgets cannot start a drag.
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
    }
    fn action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
        _: wl_data_device_manager::DndAction,
    ) {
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

#[cfg(test)]
mod paste_tests {
    use super::*;

    #[test]
    fn oversized_paste_is_an_error_not_a_truncation() {
        let mut buf = Vec::new();
        let mut over = false;
        let chunk = vec![1u8; 1 << 20];
        for _ in 0..64 {
            paste_accumulate(&mut buf, &mut over, &chunk);
        }
        assert!(!over);
        assert_eq!(buf.len(), PASTE_LIMIT);
        paste_accumulate(&mut buf, &mut over, &[1]);
        assert!(over && buf.is_empty());
        paste_accumulate(&mut buf, &mut over, &[1]);
        assert!(over && buf.is_empty());
    }
}
