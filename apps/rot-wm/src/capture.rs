//! Screen capture, one implementation for both protocols:
//! `ext-image-copy-capture-v1` with `ext-image-capture-source-v1`
//! (outputs and single windows; Smithay speaks the protocol) and
//! `wlr-screencopy-unstable-v1` (`screencopy.rs`, outputs only).
//!
//! A request becomes a [`Pending`] capture of a [`Target`] into the
//! client's buffer. It is served by the next render pass of the target's
//! output — at once, or (`copy_with_damage`, every ext frame after the
//! first) after the next pass that changed something. The capture renders
//! the target's elements once more: straight into a dmabuf, or offscreen
//! with one GPU→CPU readback into shm. Nothing blocks the event loop: the
//! reply (and the readback) waits for the GPU's fence as a loop source.
//! Output captures are in scan-out orientation (the output transform is
//! reported); window captures are the window at its output's scale. While
//! the session is locked output captures show the lock screen and window
//! captures wait. Sandboxed clients cannot bind any capture global.

// DRM/EGL, shm and libwayland handles, and fork/exec hooks have no safe API.
#![allow(unsafe_code)]

use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rot_layout::WindowId;
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::{GlesRenderbuffer, GlesRenderer};
use smithay::backend::renderer::sync::SyncPoint;
use smithay::backend::renderer::{Bind, ExportMem, Offscreen};
use smithay::output::{Output, WeakOutput};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, Mode, PostAction};
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::zwlr_screencopy_frame_v1::{
    self, ZwlrScreencopyFrameV1,
};
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm};
use smithay::utils::{Buffer as BufferCoord, Physical, Rectangle, Size, Transform};
use smithay::wayland::foreign_toplevel_list::ForeignToplevelHandle;
use smithay::wayland::image_capture_source::{
    ImageCaptureSource, ImageCaptureSourceHandler, OutputCaptureSourceHandler,
    OutputCaptureSourceState, ToplevelCaptureSourceHandler, ToplevelCaptureSourceState,
};
use smithay::wayland::image_copy_capture::{
    BufferConstraints, CaptureFailureReason, DmabufConstraints, Frame, FrameRef,
    ImageCopyCaptureHandler, ImageCopyCaptureState, Session, SessionRef,
};
use smithay::wayland::shm::with_buffer_contents_mut;
use tracing::debug;

use crate::state::{Core, Rot};

/// What a capture shows.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Output(Output),
    Window(WindowId),
}

/// A capture: what, the area (buffer pixels) and the whole image size.
#[derive(Clone, Debug)]
pub struct Target {
    pub what: What,
    pub region: Rectangle<i32, BufferCoord>,
    pub full: Size<i32, BufferCoord>,
    pub cursor: bool,
}

/// How the client is answered.
pub enum Reply {
    Wlr {
        frame: ZwlrScreencopyFrameV1,
        with_damage: bool,
    },
    Ext(Frame),
}

pub struct Pending {
    pub reply: Reply,
    pub buffer: WlBuffer,
    pub target: Target,
    /// Serve only after a render pass that changed something.
    pub wait_damage: bool,
}

pub struct Capture {
    pending: Vec<Pending>,
    sessions: Vec<(Session, Size<i32, BufferCoord>)>,
    ext: ImageCopyCaptureState,
    output_sources: OutputCaptureSourceState,
    toplevel_sources: ToplevelCaptureSourceState,
    /// dmabuf capture constraints of the primary renderer (set by the
    /// backend; shm only without).
    pub dma: Option<DmabufConstraints>,
}

/// Set on an ext session once its first frame was served.
struct Served(AtomicBool);

impl Capture {
    pub fn new(dh: &DisplayHandle) -> Capture {
        let f = crate::protocols::unrestricted;
        Capture {
            pending: Vec::new(),
            sessions: Vec::new(),
            ext: ImageCopyCaptureState::new_with_filter::<Rot, _>(dh, f),
            output_sources: OutputCaptureSourceState::new_with_filter::<Rot, _>(dh, f),
            toplevel_sources: ToplevelCaptureSourceState::new_with_filter::<Rot, _>(dh, f),
            dma: None,
        }
    }

    pub fn push(&mut self, p: Pending) {
        self.pending.push(p);
    }

    /// A wlr frame object went away.
    pub fn forget_wlr(&mut self, frame: &ZwlrScreencopyFrameV1) {
        self.pending
            .retain(|p| !matches!(&p.reply, Reply::Wlr { frame: f, .. } if f == frame));
    }

    /// The output went away: its pending captures fail.
    pub fn output_removed(&mut self, output: &Output) {
        let (gone, keep) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|p| p.target.what == What::Output(output.clone()));
        self.pending = keep;
        for p in gone {
            fail(p.reply);
        }
    }
}

/// dmabuf constraints for captures from the renderer's formats.
pub fn dma_constraints(
    node: smithay::backend::drm::DrmNode,
    formats: &smithay::backend::allocator::format::FormatSet,
) -> DmabufConstraints {
    let mut out: Vec<(Fourcc, Vec<smithay::backend::allocator::Modifier>)> = Vec::new();
    for f in formats.iter() {
        if !matches!(f.code, Fourcc::Xrgb8888 | Fourcc::Argb8888) {
            continue;
        }
        match out.iter_mut().find(|(c, _)| *c == f.code) {
            Some((_, m)) => m.push(f.modifier),
            None => out.push((f.code, vec![f.modifier])),
        }
    }
    DmabufConstraints { node, formats: out }
}

fn fail(reply: Reply) {
    match reply {
        Reply::Wlr { frame, .. } => frame.failed(),
        Reply::Ext(f) => f.fail(CaptureFailureReason::Unknown),
    }
}

fn succeed(reply: Reply, target: &Target, now: Duration) {
    match reply {
        Reply::Wlr { frame, with_damage } => {
            frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
            if with_damage {
                let s = target.region.size;
                frame.damage(0, 0, s.w as u32, s.h as u32);
            }
            let secs = now.as_secs();
            frame.ready(
                (secs >> 32) as u32,
                (secs & 0xffff_ffff) as u32,
                now.subsec_nanos(),
            );
        }
        Reply::Ext(f) => {
            let t = match &target.what {
                What::Output(o) => o.current_transform(),
                What::Window(_) => Transform::Normal,
            };
            f.success(t, None, now);
        }
    }
}

/// Output size in buffer pixels (mode size; the transform is applied by
/// rendering).
pub fn output_size(o: &Output) -> Option<Size<i32, BufferCoord>> {
    let m = o.current_mode()?;
    Some(Size::from((m.size.w, m.size.h)))
}

/// A window's capture size: its geometry at its output's scale.
fn window_size(c: &Core, id: WindowId) -> Option<Size<i32, BufferCoord>> {
    let w = c.windows.get(&id)?;
    let scale = window_scale(c, id);
    let s = w
        .geometry()
        .size
        .to_f64()
        .to_physical(scale)
        .to_i32_round::<i32>();
    (s.w > 0 && s.h > 0).then(|| Size::from((s.w, s.h)))
}

fn window_scale(c: &Core, id: WindowId) -> f64 {
    window_output(c, id).map_or(1.0, |o| o.current_scale().fractional_scale())
}

fn window_output(c: &Core, id: WindowId) -> Option<Output> {
    let o = c.wm.state.window(id)?.output?;
    c.output_by_id(o).cloned()
}

/// The output whose render pass serves `t`.
fn serving_output(c: &Core, t: &Target) -> Option<Output> {
    match &t.what {
        What::Output(o) => Some(o.clone()),
        What::Window(id) => window_output(c, *id),
    }
}

/// Serve the captures waiting for `output`'s render pass (`damaged` =
/// the pass changed something). Called by the backends after each pass.
pub fn serve(c: &mut Core, r: &mut GlesRenderer, output: &Output, damaged: bool) {
    if c.capture.pending.is_empty() {
        return;
    }
    let locked = c.lock.is_locked();
    let mut todo = Vec::new();
    let mut keep = Vec::new();
    for p in std::mem::take(&mut c.capture.pending) {
        let mine = serving_output(c, &p.target).as_ref() == Some(output);
        let window_locked = locked && matches!(p.target.what, What::Window(_));
        if mine && (damaged || !p.wait_damage) && !window_locked {
            todo.push(p);
        } else {
            keep.push(p);
        }
    }
    c.capture.pending = keep;
    for p in todo {
        match render(c, r, &p.target, &p.buffer) {
            Ok(rb) => finish_later(c, p, rb),
            Err(e) => {
                debug!(error = %e, "capture failed");
                fail(p.reply);
            }
        }
    }
}

/// A rendered capture waiting for the GPU.
enum Rendered {
    /// Rendered straight into the client's dmabuf.
    Dma(SyncPoint),
    /// Rendered offscreen; read back into shm when done.
    Shm(GlesRenderbuffer, SyncPoint),
}

fn render(
    c: &mut Core,
    r: &mut GlesRenderer,
    t: &Target,
    buffer: &WlBuffer,
) -> Result<Rendered, String> {
    let mut elements = std::mem::take(&mut c.elements);
    let (clear, scale, transform) = match &t.what {
        What::Output(o) => (
            crate::render::output_elements(c, r, o, t.cursor, &mut elements),
            o.current_scale().fractional_scale(),
            o.current_transform(),
        ),
        What::Window(id) => {
            let scale = window_scale(c, *id);
            crate::render::window_capture_elements(c, r, *id, scale, &mut elements);
            ([0.0, 0.0, 0.0, 0.0], scale, Transform::Normal)
        }
    };
    let size: Size<i32, Physical> = (t.full.w, t.full.h).into();
    let mut dt = OutputDamageTracker::new(size, scale, transform);
    let res = (|| {
        if let Ok(d) = smithay::wayland::dmabuf::get_dmabuf(buffer) {
            let mut d = d.clone();
            let mut fb = r.bind(&mut d).map_err(|e| format!("bind dmabuf: {e:?}"))?;
            let res = dt
                .render_output(r, &mut fb, 0, &elements, clear)
                .map_err(|e| format!("render: {e:?}"))?;
            Ok(Rendered::Dma(res.sync))
        } else {
            let mut rb: GlesRenderbuffer = r
                .create_buffer(Fourcc::Xrgb8888, t.full)
                .map_err(|e| format!("offscreen buffer: {e:?}"))?;
            let sync = {
                let mut fb = r.bind(&mut rb).map_err(|e| format!("bind: {e:?}"))?;
                dt.render_output(r, &mut fb, 0, &elements, clear)
                    .map_err(|e| format!("render: {e:?}"))?
                    .sync
            };
            Ok(Rendered::Shm(rb, sync))
        }
    })();
    elements.clear();
    c.elements = elements;
    res
}

/// Answer once the GPU is done: a fence becomes a one-shot loop source;
/// without an exportable fence (rare drivers) the wait happens here.
fn finish_later(c: &mut Core, p: Pending, rendered: Rendered) {
    let sync = match &rendered {
        Rendered::Dma(s) | Rendered::Shm(_, s) => s.clone(),
    };
    let fence: Option<OwnedFd> = (!sync.is_reached()).then(|| sync.export()).flatten();
    let mut job = Some((p, rendered));
    let Some(fd) = fence else {
        if !sync.is_reached() {
            let _ = sync.wait();
        }
        if let Some((p, rendered)) = job.take() {
            c.handle.insert_idle(move |rot| complete(rot, p, rendered));
        }
        return;
    };
    let res = c.handle.insert_source(
        Generic::new(fd, Interest::READ, Mode::OneShot),
        move |_, _, rot| {
            if let Some((p, rendered)) = job.take() {
                complete(rot, p, rendered);
            }
            Ok(PostAction::Remove)
        },
    );
    if let Err(e) = res {
        debug!(error = %e, "capture fence source");
    }
}

fn complete(rot: &mut Rot, p: Pending, rendered: Rendered) {
    let res = match rendered {
        Rendered::Dma(_) => Ok(()),
        Rendered::Shm(mut rb, _) => rot
            .backend
            .with_renderer(|r| read_back(r, &mut rb, &p.target, &p.buffer))
            .unwrap_or_else(|| Err("renderer gone".into())),
    };
    match res {
        Ok(()) => {
            let now: Duration = rot.c.clock.now().into();
            succeed(p.reply, &p.target, now);
        }
        Err(e) => {
            debug!(error = %e, "capture readback failed");
            fail(p.reply);
        }
    }
}

fn read_back(
    r: &mut GlesRenderer,
    rb: &mut GlesRenderbuffer,
    t: &Target,
    buffer: &WlBuffer,
) -> Result<(), String> {
    let fb = r.bind(rb).map_err(|e| format!("bind: {e:?}"))?;
    let mapping = r
        .copy_framebuffer(&fb, t.region, Fourcc::Xrgb8888)
        .map_err(|e| format!("readback: {e:?}"))?;
    drop(fb);
    let pixels = r.map_texture(&mapping).map_err(|e| format!("map: {e:?}"))?;
    let (w, h) = (t.region.size.w as usize, t.region.size.h as usize);
    with_buffer_contents_mut(buffer, |ptr, len, b| {
        let stride = b.stride as usize;
        for y in 0..h {
            let dst = b.offset as usize + y * stride;
            let src = y * w * 4;
            if dst + w * 4 > len || src + w * 4 > pixels.len() {
                break;
            }
            // SAFETY: bounds checked against the pool length above; the
            // pool mapping is valid for the duration of the closure.
            unsafe {
                std::ptr::copy_nonoverlapping(pixels.as_ptr().add(src), ptr.add(dst), w * 4);
            }
        }
    })
    .map_err(|e| format!("shm access: {e:?}"))
}

// ---- ext-image-copy-capture ----------------------------------------------------

fn source_target(c: &Core, source: &ImageCaptureSource, cursor: bool) -> Option<Target> {
    let what = if let Some(o) = source.user_data().get::<WeakOutput>() {
        let o = o.upgrade()?;
        c.output_id(&o)?;
        What::Output(o)
    } else {
        What::Window(*source.user_data().get::<WindowId>()?)
    };
    let full = match &what {
        What::Output(o) => output_size(o)?,
        What::Window(id) => window_size(c, *id)?,
    };
    Some(Target {
        what,
        region: Rectangle::from_size(full),
        full,
        cursor,
    })
}

fn constraints(c: &Core, size: Size<i32, BufferCoord>) -> BufferConstraints {
    BufferConstraints {
        size,
        shm: vec![wl_shm::Format::Xrgb8888, wl_shm::Format::Argb8888],
        dma: c.capture.dma.clone(),
    }
}

/// Keep ext sessions in step with their sources: new sizes are sent as
/// constraints, sessions of vanished outputs/windows are stopped.
pub fn refresh(rot: &mut Rot) {
    let c = &mut rot.c;
    // Window captures of closed windows fail.
    if c.capture
        .pending
        .iter()
        .any(|p| matches!(p.target.what, What::Window(id) if !c.windows.contains_key(&id)))
    {
        let (gone, keep): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut c.capture.pending)
            .into_iter()
            .partition(
                |p| matches!(p.target.what, What::Window(id) if !c.windows.contains_key(&id)),
            );
        c.capture.pending = keep;
        for p in gone {
            fail(p.reply);
        }
    }
    if c.capture.sessions.is_empty() {
        return;
    }
    let mut sessions = std::mem::take(&mut c.capture.sessions);
    sessions.retain_mut(|(s, size)| {
        let Some(t) = source_target(c, &s.source(), false) else {
            return false; // dropping the Session stops it
        };
        if t.full != *size {
            *size = t.full;
            s.update_constraints(constraints(c, t.full));
        }
        true
    });
    c.capture.sessions = sessions;
}

impl ImageCaptureSourceHandler for Rot {}

impl OutputCaptureSourceHandler for Rot {
    fn output_capture_source_state(&mut self) -> &mut OutputCaptureSourceState {
        &mut self.c.capture.output_sources
    }

    fn output_source_created(&mut self, source: ImageCaptureSource, output: &Output) {
        source.user_data().insert_if_missing(|| output.downgrade());
    }
}

impl ToplevelCaptureSourceHandler for Rot {
    fn toplevel_capture_source_state(&mut self) -> &mut ToplevelCaptureSourceState {
        &mut self.c.capture.toplevel_sources
    }

    fn toplevel_source_created(
        &mut self,
        source: ImageCaptureSource,
        toplevel: ForeignToplevelHandle,
    ) {
        if let Some(id) = self.c.toplevels.window_of(&toplevel) {
            source.user_data().insert_if_missing(|| id);
        }
    }
}

impl ImageCopyCaptureHandler for Rot {
    fn image_copy_capture_state(&mut self) -> &mut ImageCopyCaptureState {
        &mut self.c.capture.ext
    }

    fn capture_constraints(&mut self, source: &ImageCaptureSource) -> Option<BufferConstraints> {
        let t = source_target(&self.c, source, false)?;
        Some(constraints(&self.c, t.full))
    }

    fn new_session(&mut self, session: Session) {
        let Some(t) = source_target(&self.c, &session.source(), false) else {
            return; // dropped: stopped
        };
        session
            .user_data()
            .insert_if_missing(|| Served(AtomicBool::new(false)));
        self.c.capture.sessions.push((session, t.full));
    }

    fn frame(&mut self, session: &SessionRef, frame: Frame) {
        let Some(target) = source_target(&self.c, &session.source(), session.draw_cursor()) else {
            frame.fail(CaptureFailureReason::Stopped);
            return;
        };
        let first = !session
            .user_data()
            .get::<Served>()
            .is_some_and(|s| s.0.swap(true, Ordering::Relaxed));
        let Some(output) = serving_output(&self.c, &target) else {
            frame.fail(CaptureFailureReason::Unknown);
            return;
        };
        let buffer = frame.buffer();
        self.c.capture.push(Pending {
            reply: Reply::Ext(frame),
            buffer,
            target,
            wait_damage: !first,
        });
        if first && let Some(e) = self.c.outputs.iter_mut().find(|e| e.output == output) {
            e.redraw.needed = true;
        }
        self.queue_redraw(&output);
    }

    fn frame_aborted(&mut self, frame: FrameRef) {
        self.c
            .capture
            .pending
            .retain(|p| !matches!(&p.reply, Reply::Ext(f) if *f == frame));
    }
}
