use std::time::Instant;

use anyhow::{Context, Result};
use sctk::output::{OutputHandler, OutputState};
use sctk::reexports::client::protocol::{wl_output, wl_surface};
use sctk::reexports::client::{Connection, Proxy, QueueHandle};
use sctk::reexports::protocols::xdg::shell::client::xdg_toplevel::ResizeEdge;
use sctk::shell::WaylandSurface;
use sctk::shell::wlr_layer::{LayerShellHandler, LayerSurface, LayerSurfaceConfigure};
use sctk::shell::xdg::window::{Window, WindowConfigure, WindowDecorations, WindowHandler};
use smithay_client_toolkit as sctk;

use crate::geom::Damage;
use crate::surfaces::{OutputEvent, OutputId, SurfaceId};
use crate::ui::Ui;

use super::State;
use super::protocols::Proto;
use super::spec::{Extent, LayerSpec, SurfaceKind, WindowSpec, apply_layer, screen_cap};
use super::win::{Kind, Surf, Win, WinId};

impl State {
    pub(super) fn open_surface(
        &mut self,
        spec: WindowSpec,
        output: Option<OutputId>,
        ui: Ui,
    ) -> Result<SurfaceId> {
        let qh = self.qh.clone();
        let wl = self.compositor.create_surface(&qh);
        let id = self.alloc_id();
        let (fractional, viewport) = self.scale_objects(&wl, id, &qh);
        let mut logical = (0, 0);
        let surf = match &spec.kind {
            SurfaceKind::Toplevel { width, height } => {
                let xdg = self.xdg.as_ref().context("xdg_wm_base missing")?;
                let w = xdg.create_window(wl, WindowDecorations::RequestServer, &qh);
                w.set_title(spec.title.clone());
                w.set_app_id(spec.app_id.clone());
                if let (Some(tag), Some(mgr)) = (&spec.tag, &self.toplevel_tag) {
                    mgr.set_toplevel_tag(w.xdg_toplevel(), tag.clone());
                }
                let (ow, oh) = self.output_size(output.and_then(|o| self.wl_output(o)).as_ref());
                logical = ((*width).min(screen_cap(ow)), (*height).min(screen_cap(oh)));
                w.commit();
                Surf::Window(w)
            }
            SurfaceKind::Layer(ls) => {
                let shell = self
                    .layer_shell
                    .as_ref()
                    .context("the compositor does not offer wlr-layer-shell")?;
                let out = output.and_then(|o| self.wl_output(o));
                let l = shell.create_layer_surface(
                    &qh,
                    wl,
                    ls.layer,
                    Some(ls.namespace.clone()),
                    out.as_ref(),
                );
                apply_layer(&l, ls);
                Surf::Layer(l)
            }
            SurfaceKind::Lock => {
                let lock = self
                    .session_lock
                    .as_ref()
                    .context("lock surfaces need a session lock")?;
                let out = output
                    .and_then(|o| self.wl_output(o))
                    .context("a lock surface needs an output")?;
                Surf::Lock(lock.create_lock_surface(wl, &out, &qh))
            }
        };
        let is_layer = matches!(surf, Surf::Layer(_));
        self.wins.push(Win {
            id,
            kind: Kind::Surface(Box::new(spec)),
            surf,
            ui,
            viewport,
            fractional,
            int_scale: 1,
            frac_scale: None,
            logical,
            output: None,
            configured: false,
            frame_pending: false,
            buffers: Vec::new(),
            pending: Damage::default(),
            pool: None,
            opened: Some(Instant::now()),
            min: (0, 0),
            opaque: None,
            render: rot_text::RenderConfig::default(),
        });
        let sid = SurfaceId::new(id);
        self.reg.add_surface(sid, output);
        if is_layer {
            let out = self.output_size(output.and_then(|o| self.wl_output(o)).as_ref());
            self.place_layer(self.wins.len() - 1, out);
        }
        Ok(sid)
    }

    pub(super) fn close_surface(&mut self, id: SurfaceId) {
        let free_dialog = self
            .idx(id.raw())
            .and_then(|i| self.win(i))
            .is_some_and(|w| matches!(&w.kind, Kind::Dialog(d) if d.parent.is_none()));
        if self.reg.contains(id) || free_dialog {
            self.remove_tree(id.raw());
        }
    }

    pub(super) fn begin_move(&mut self, id: SurfaceId, resize: bool) {
        let (Some(seat), Some(i)) = (self.seat.clone(), self.idx(id.raw())) else {
            return;
        };
        let serial = self.serial;
        let Some(Surf::Window(w)) = self.win_mut(i).map(|w| &w.surf) else {
            return;
        };
        if resize {
            w.resize(&seat, serial, ResizeEdge::BottomRight);
        } else {
            w.move_(&seat, serial);
        }
    }

    pub(super) fn set_layer(&mut self, id: SurfaceId, spec: LayerSpec) {
        let Some(i) = self.idx(id.raw()) else { return };
        let Some(win) = self.win_mut(i) else { return };
        let Kind::Surface(w) = &mut win.kind else {
            return;
        };
        let SurfaceKind::Layer(ls) = &mut w.kind else {
            return;
        };
        *ls = spec.clone();
        if let Surf::Layer(l) = &win.surf {
            apply_layer(l, &spec);
        }
        let before = win.logical;
        let o = self.reg.output_of(id).and_then(|o| self.wl_output(o));
        let out = self.output_size(o.as_ref());
        self.place_layer(i, out);
        if let Some(win) = self.win_mut(i)
            && win.logical != before
        {
            win.apply_size();
        }
    }

    pub(super) fn set_title(&mut self, id: WinId, title: String) {
        let Some(i) = self.idx(id) else { return };
        let Some(win) = self.win_mut(i) else { return };
        if let (Kind::Surface(spec), Surf::Window(w)) = (&mut win.kind, &win.surf)
            && spec.title != title
        {
            w.set_title(title.clone());
            spec.title = title;
        }
    }

    pub(super) fn set_fullscreen(&mut self, id: WinId, on: bool) {
        let Some(i) = self.idx(id) else { return };
        if let Some(win) = self.win(i)
            && let (Kind::Surface(_), Surf::Window(w)) = (&win.kind, &win.surf)
        {
            if on {
                w.set_fullscreen(None);
            } else {
                w.unset_fullscreen();
            }
        }
    }

    pub(super) fn minimize(&mut self, id: WinId) {
        let Some(i) = self.idx(id) else { return };
        if let Some(win) = self.win(i)
            && let (Kind::Surface(_), Surf::Window(w)) = (&win.kind, &win.surf)
        {
            w.set_minimized();
        }
    }

    pub(super) fn inhibit_idle(&mut self, id: WinId, on: bool) {
        let Some(i) = self.idx(id) else { return };
        let Some(win) = self.win(i) else { return };
        if !matches!(win.kind, Kind::Surface(_)) {
            return;
        }
        let held = self.inhibitors.iter().position(|(w, _)| *w == id);
        match (on, held) {
            (true, None) => match &self.idle_mgr {
                Some(m) => {
                    let inh = m.create_inhibitor(win.surf.wl(), &self.qh, Proto);
                    self.inhibitors.push((id, inh));
                }
                None if !self.idle_logged => {
                    self.idle_logged = true;
                    eprintln!(
                        "rot-ui: the compositor offers no idle inhibit; inhibit_idle ignored"
                    );
                }
                None => {}
            },
            (false, Some(p)) => self.inhibitors.remove(p).1.destroy(),
            _ => {}
        }
    }

    pub(super) fn scale_notify(&mut self, i: usize) {
        if let Some(w) = self.win(i)
            && matches!(w.kind, Kind::Surface(_))
        {
            let (id, scale) = (SurfaceId::new(w.id), w.scale());
            self.with_app(|app, h| app.scale_changed(h, id, scale));
        }
    }

    pub(super) fn output_size(&self, o: Option<&wl_output::WlOutput>) -> (i32, i32) {
        output_extent(&self.output_state, o)
    }

    pub(super) fn place_layer(&mut self, i: usize, out: (i32, i32)) {
        let Some(win) = self.wins.get_mut(i) else {
            return;
        };
        let Kind::Surface(spec) = &win.kind else {
            return;
        };
        let SurfaceKind::Layer(ls) = &spec.kind else {
            return;
        };
        let ls = ls.clone();
        win.ui.set_transparent(!ls.opaque);
        let Surf::Layer(l) = &win.surf else {
            return;
        };
        let l = l.clone();
        let w = ls.width.resolve(out.0);
        let h = match ls.height {
            Extent::Content { max } => {
                let (_, ph) = win.ui.preferred_size(Some(w as f32));
                (ph.ceil() as u32).min(max).max(1)
            }
            e => e.resolve(out.1),
        };
        let top = ls.margin_top.resolve(out.1) as i32;
        l.set_size(w, h);
        l.set_margin(top, ls.margin_right, ls.margin_bottom, ls.margin_left);

        if w > 0 {
            win.logical.0 = w;
        }
        if h > 0 {
            win.logical.1 = h;
        }
        l.commit();
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, o: wl_output::WlOutput) {
        self.output_changed(&o);
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, o: wl_output::WlOutput) {
        self.output_changed(&o);
    }
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, o: wl_output::WlOutput) {
        let id = output_id(&o);
        self.reg.remove_output(id);
        if self.started {
            self.with_app(|app, h| app.output(h, OutputEvent::Removed(id)));
        }
    }
}

impl State {
    pub(super) fn output_changed(&mut self, o: &wl_output::WlOutput) {
        for i in 0..self.wins.len() {
            if self
                .wins
                .get(i)
                .is_some_and(|w| w.output.as_ref() == Some(o))
            {
                self.sync_render_config(i);
            }
        }
        let Some(info) = self.output_info(o) else {
            return;
        };
        let new = self.reg.upsert_output(info.clone());
        if self.started {
            let ev = if new {
                OutputEvent::Added(info)
            } else {
                OutputEvent::Changed(info)
            };
            self.with_app(|app, h| app.output(h, ev));
        }
    }
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        let Some(i) = self.win_at(layer.wl_surface()) else {
            return;
        };
        let Some(id) = self.win(i).map(|w| w.id) else {
            return;
        };
        self.remove_tree(id);
        self.with_app(|app, h| app.surface_closed(h, SurfaceId::new(id)));
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        c: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(i) = self.win_at(layer.wl_surface()) else {
            return;
        };
        let Some(w) = self.win_mut(i) else { return };
        let (nw, nh) = c.new_size;
        if nw > 0 {
            w.logical.0 = nw;
        }
        if nh > 0 {
            w.logical.1 = nh;
        }
        w.configured = true;
        w.apply_size();
        self.draw_win(i, qh);
    }
}

impl State {
    pub(super) fn toplevel_configured(
        &mut self,
        qh: &QueueHandle<State>,
        surface: &wl_surface::WlSurface,
        c: &WindowConfigure,
    ) {
        let Some(i) = self.win_at(surface) else {
            return;
        };
        let Some(w) = self.win_mut(i) else { return };
        if let Some(nw) = c.new_size.0 {
            w.logical.0 = nw.get();
        }
        if let Some(nh) = c.new_size.1 {
            w.logical.1 = nh.get();
        }
        w.ui.set_window_focused(c.is_activated());
        if matches!(w.kind, Kind::Surface(_)) {
            use sctk::reexports::csd_frame::WindowState;
            w.ui.set_window_state(
                c.state.contains(WindowState::FULLSCREEN),
                c.state.contains(WindowState::MAXIMIZED),
            );
        }
        w.ui.set_visible(
            !c.state
                .contains(sctk::reexports::csd_frame::WindowState::SUSPENDED),
        );
        w.configured = true;
        w.apply_size();
        self.draw_win(i, qh);
    }

    pub(super) fn close_requested_for(&mut self, surface: &wl_surface::WlSurface) {
        if let Some(w) = self.win_at(surface).and_then(|i| self.win_mut(i)) {
            w.ui.close_requested();
        }
    }
}

impl WindowHandler for State {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, w: &Window) {
        self.close_requested_for(w.wl_surface());
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        w: &Window,
        c: WindowConfigure,
        _: u32,
    ) {
        self.toplevel_configured(qh, w.wl_surface(), &c);
    }
}

pub(super) fn output_id(o: &wl_output::WlOutput) -> OutputId {
    OutputId::new(o.id().protocol_id())
}

pub(super) fn output_extent(state: &OutputState, o: Option<&wl_output::WlOutput>) -> (i32, i32) {
    let info = match o {
        Some(o) => state.info(o),
        None => state.outputs().next().and_then(|o| state.info(&o)),
    };
    info.and_then(|i| i.logical_size).unwrap_or((1280, 800))
}
