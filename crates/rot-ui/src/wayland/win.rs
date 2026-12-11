use std::time::Instant;

use sctk::compositor::{CompositorHandler, FrameCallbackData, Region};
use sctk::reexports::client::protocol::{wl_output, wl_shm, wl_surface};
use sctk::reexports::client::{Connection, QueueHandle};
use sctk::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use sctk::reexports::protocols::wp::viewporter::client::wp_viewport::WpViewport;
use sctk::reexports::protocols::xdg::shell::client::{xdg_surface, xdg_toplevel};
use sctk::session_lock::SessionLockSurface;
use sctk::shell::WaylandSurface;
use sctk::shell::wlr_layer::LayerSurface;
use sctk::shell::xdg::XdgSurface as XdgSurfaceExt;
use sctk::shell::xdg::dialog::Dialog;
use sctk::shell::xdg::popup::Popup;
use sctk::shell::xdg::window::Window;
use sctk::shm::slot::{Buffer, SlotPool};
use sctk::shm::{Shm, ShmHandler};
use smithay_client_toolkit as sctk;

use rot_text::{Antialias, RenderConfig};

use crate::geom::{Damage, PxRect};
use crate::paint::Painter;
use crate::ui::Ui;

use super::State;
use super::dialogs::DialogInfo;
use super::popups::PopupInfo;
use super::spec::{WindowSpec, screen_cap};
use super::surface::output_extent;

pub(super) struct Buf {
    pub(super) buffer: Buffer,
    pub(super) size: (u32, u32),

    pub(super) stale: Damage,
}

pub(super) const MAX_BUFFERS: usize = 3;

const LCD_MAX_SCALE: f32 = 1.75;

const MIN_POOL: usize = 64 * 64 * 4 * 2;

pub(super) fn pool_size_for(size: (u32, u32)) -> usize {
    (size.0 as usize * size.1 as usize * 4 * 2).max(MIN_POOL)
}

pub(super) fn pool_should_shrink(pool_len: usize, size: (u32, u32), in_flight: bool) -> bool {
    !in_flight && pool_len > 4 * pool_size_for(size)
}

pub(super) type WinId = u32;

pub(super) fn render_config(
    subpixel: wl_output::Subpixel,
    transform: wl_output::Transform,
    scale: f32,
) -> RenderConfig {
    let upright = transform == wl_output::Transform::Normal && scale < LCD_MAX_SCALE;
    let antialias = match subpixel {
        wl_output::Subpixel::HorizontalRgb if upright => Antialias::SubpixelRgb,
        wl_output::Subpixel::HorizontalBgr if upright => Antialias::SubpixelBgr,
        _ => Antialias::Grayscale,
    };
    RenderConfig {
        antialias,
        ..RenderConfig::default()
    }
}

pub(super) enum Surf {
    Window(Window),
    Layer(LayerSurface),
    Popup(Popup),
    Dialog(Dialog),
    Lock(SessionLockSurface),
}

impl Surf {
    pub(super) fn wl(&self) -> &wl_surface::WlSurface {
        match self {
            Surf::Window(w) => w.wl_surface(),
            Surf::Layer(l) => l.wl_surface(),
            Surf::Popup(p) => p.wl_surface(),
            Surf::Dialog(d) => d.wl_surface(),
            Surf::Lock(l) => l.wl_surface(),
        }
    }

    pub(super) fn toplevel(&self) -> Option<&xdg_toplevel::XdgToplevel> {
        match self {
            Surf::Window(w) => Some(w.xdg_toplevel()),
            Surf::Dialog(d) => Some(d.xdg_toplevel()),
            Surf::Layer(_) | Surf::Popup(_) | Surf::Lock(_) => None,
        }
    }

    pub(super) fn xdg_surface(&self) -> Option<xdg_surface::XdgSurface> {
        match self {
            Surf::Window(w) => Some(XdgSurfaceExt::xdg_surface(w).clone()),
            Surf::Popup(p) => Some(p.xdg_surface().clone()),
            Surf::Dialog(d) => Some(d.xdg_surface().clone()),
            Surf::Layer(_) | Surf::Lock(_) => None,
        }
    }
}

pub(super) enum Kind {
    Surface(Box<WindowSpec>),
    Popup(PopupInfo),
    Dialog(DialogInfo),
}

pub(super) struct Win {
    pub(super) id: WinId,
    pub(super) kind: Kind,
    pub(super) surf: Surf,
    pub(super) ui: Ui,
    pub(super) viewport: Option<WpViewport>,
    pub(super) fractional: Option<WpFractionalScaleV1>,
    pub(super) int_scale: i32,
    pub(super) frac_scale: Option<f32>,
    pub(super) logical: (u32, u32),

    pub(super) output: Option<wl_output::WlOutput>,
    pub(super) configured: bool,
    pub(super) frame_pending: bool,
    pub(super) buffers: Vec<Buf>,
    pub(super) pending: Damage,

    pub(super) pool: Option<SlotPool>,
    pub(super) opened: Option<Instant>,
    pub(super) min: (u32, u32),
    pub(super) opaque: Option<(u32, u32)>,
    pub(super) render: RenderConfig,
}

impl Win {
    fn label(&self) -> &'static str {
        match (&self.kind, &self.surf) {
            (Kind::Popup(_), _) => "popup",
            (Kind::Dialog(_), _) => "dialog",
            (Kind::Surface(_), Surf::Layer(_)) => "layer",
            (Kind::Surface(_), Surf::Lock(_)) => "lock",
            (Kind::Surface(_), _) => "window",
        }
    }

    pub(super) fn scale(&self) -> f32 {
        self.frac_scale.unwrap_or(self.int_scale as f32)
    }

    pub(super) fn apply_size(&mut self) {
        let (w, h) = self.logical;
        let s = self.scale();
        self.ui.resize(w as f32, h as f32, s);
        if let (Some(vp), true) = (&self.viewport, self.frac_scale.is_some()) {
            if w > 0 && h > 0 {
                vp.set_destination(w as i32, h as i32);
            } else {
                vp.set_destination(-1, -1);
            }
        }
    }
}

impl State {
    pub(super) fn sync_render_config(&mut self, i: usize) {
        let Some(win) = self.wins.get(i) else {
            return;
        };
        let scale = win.scale();
        let config = win
            .output
            .as_ref()
            .and_then(|o| self.output_state.info(o))
            .map_or_else(RenderConfig::default, |info| {
                render_config(info.subpixel, info.transform, scale)
            });
        if let Some(win) = self.wins.get_mut(i)
            && win.render != config
        {
            win.render = config;
            win.ui.damage_all();
        }
    }

    pub(super) fn draw_all(&mut self, qh: &QueueHandle<State>) {
        for i in 0..self.wins.len() {
            self.draw_win(i, qh);
        }
    }

    pub(super) fn draw_win(&mut self, i: usize, qh: &QueueHandle<State>) {
        self.commit_damage(i, qh);
        let Some(win) = self.wins.get_mut(i) else {
            return;
        };

        if win.configured && !win.frame_pending && !win.buffers.is_empty() && win.ui.wants_frame() {
            let wl = win.surf.wl().clone();
            wl.frame(qh, FrameCallbackData(wl.clone()));
            win.frame_pending = true;
            wl.commit();
        }
    }

    fn commit_damage(&mut self, i: usize, qh: &QueueHandle<State>) {
        let Some(win) = self.wins.get_mut(i) else {
            return;
        };
        if !win.configured || win.frame_pending {
            return;
        }
        let wl = win.surf.wl().clone();
        let started = rot_base::stats::snapshot();
        win.ui.take_damage().take_into(&mut win.pending);
        if win.ui.take_relaid()
            && matches!(win.kind, Kind::Surface(_) | Kind::Dialog(_))
            && let Some(top) = win.surf.toplevel()
        {
            let (sw, sh) = output_extent(&self.output_state, win.output.as_ref());
            let (mw, mh) = win.ui.min_content_size();
            let min = (
                (mw.ceil().max(1.0) as u32).min(screen_cap(sw)),
                (mh.ceil().max(1.0) as u32).min(screen_cap(sh)),
            );
            if min != win.min {
                win.min = min;
                top.set_min_size(min.0 as i32, min.1 as i32);
                wl.commit();
            }
        }
        if win.pending.is_empty() {
            return;
        }
        let (w, h) = win.ui.buffer_size();
        if w == 0 || h == 0 {
            return;
        }
        let want = win.ui.opaque().then_some(win.logical);
        if want != win.opaque {
            win.opaque = want;
            match want {
                Some((lw, lh)) => match Region::new(&self.compositor) {
                    Ok(region) => {
                        region.add(0, 0, lw as i32, lh as i32);
                        wl.set_opaque_region(Some(region.wl_region()));
                    }
                    Err(e) => eprintln!("rot-ui: opaque region: {e}"),
                },
                None => wl.set_opaque_region(None),
            }
        }
        win.buffers.retain(|b| b.size == (w, h));

        let in_flight = win
            .buffers
            .iter()
            .any(|b| b.buffer.slot().has_active_buffers());
        if let Some(p) = &win.pool
            && pool_should_shrink(p.len(), (w, h), in_flight)
        {
            win.buffers.clear();
            win.pool = None;
        }
        if win.pool.is_none() {
            match SlotPool::new(pool_size_for((w, h)), &self.shm) {
                Ok(p) => win.pool = Some(p),
                Err(e) => {
                    eprintln!("rot-ui: cannot create a shm pool: {e}");
                    return;
                }
            }
        }
        let Some(pool) = win.pool.as_mut() else {
            return;
        };
        let free = win
            .buffers
            .iter()
            .position(|b| b.buffer.canvas(pool).is_some());
        let idx = match free {
            Some(b) => b,
            None if win.buffers.len() < MAX_BUFFERS => {
                let Ok((buffer, _)) =
                    pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)
                else {
                    eprintln!("rot-ui: cannot allocate a {w}x{h} shm buffer");
                    return;
                };
                let mut stale = Damage::default();
                stale.add(PxRect::new(0, 0, w as i32, h as i32));
                win.buffers.push(Buf {
                    buffer,
                    size: (w, h),
                    stale,
                });
                win.buffers.len() - 1
            }

            None => {
                wl.frame(qh, FrameCallbackData(wl.clone()));
                win.frame_pending = true;
                wl.commit();
                return;
            }
        };
        let mut frame = Damage::default();
        win.pending.take_into(&mut frame);
        for b in &mut win.buffers {
            b.stale.merge(&frame);
        }
        let mut region = Damage::default();
        let Some(buf) = win.buffers.get_mut(idx) else {
            return;
        };
        buf.stale.take_into(&mut region);
        let Some(canvas) = buf.buffer.canvas(pool) else {
            return;
        };
        let mut painter = Painter::new(canvas, w, h, rot_text::PixelOrder::Bgra);
        win.ui.set_render_config(win.render);
        win.ui.paint(&mut painter, region.rects());
        for r in &frame {
            wl.damage_buffer(r.x0, r.y0, r.w(), r.h());
        }
        wl.frame(qh, FrameCallbackData(wl.clone()));
        if let Err(e) = buf.buffer.attach_to(&wl) {
            eprintln!("rot-ui: attaching buffer: {e}");
            return;
        }
        win.frame_pending = true;
        wl.commit();
        if let Some(opened) = win.opened.take() {
            crate::report::first_commit(&self.app_id, win.label(), opened);
        }
        let full = frame
            .rects()
            .iter()
            .any(|r| (r.w(), r.h()) == (w as i32, h as i32));
        crate::report::frame(&started, full);
        if let Some(t) = self.input_at.take() {
            crate::report::input_to_commit(t);
        }
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        let Some(i) = self.win_at(surface) else {
            return;
        };
        let Some(w) = self.win_mut(i) else { return };

        if w.fractional.is_some() || w.int_scale == factor {
            return;
        }
        w.int_scale = factor.max(1);
        surface.set_buffer_scale(w.int_scale);
        w.apply_size();
        self.sync_render_config(i);
        self.scale_notify(i);
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if let Some(i) = self.win_at(surface) {
            if let Some(w) = self.win_mut(i) {
                w.frame_pending = false;
                w.ui.frame(std::time::Instant::now());
            }
            self.draw_win(i, qh);
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if let Some(i) = self.win_at(surface)
            && let Some(w) = self.win_mut(i)
        {
            w.output = Some(output.clone());
            self.sync_render_config(i);
        }

        if let Some(i) = self.win_at(surface)
            && let Some(w) = self.win(i)
            && matches!(w.surf, Surf::Layer(_))
            && matches!(w.kind, Kind::Surface(_))
        {
            let before = w.logical;
            let out = self.output_size(Some(output));
            self.place_layer(i, out);
            if let Some(w) = self.win_mut(i)
                && w.logical != before
            {
                w.apply_size();
            }
        }
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if let Some(i) = self.win_at(surface)
            && let Some(w) = self.win_mut(i)
            && w.output.as_ref() == Some(output)
        {
            w.output = None;
            self.sync_render_config(i);
        }
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}
