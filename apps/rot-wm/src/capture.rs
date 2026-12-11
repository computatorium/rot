use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rot_layout::WindowId;
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::{GlesMapping, GlesRenderbuffer, GlesRenderer};
use smithay::backend::renderer::sync::SyncPoint;
use smithay::backend::renderer::{Bind, ExportMem, Offscreen};
use smithay::output::{Output, WeakOutput};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{Interest, Mode, PostAction};
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::zwlr_screencopy_frame_v1::{
    self, ZwlrScreencopyFrameV1,
};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm};
use smithay::reexports::wayland_server::{Client, DisplayHandle, Resource};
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

const PENDING_PER_CLIENT: usize = 16;
const WLR_RECENT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Output(Output),
    Window(WindowId),
}

#[derive(Clone, Debug)]
pub struct Target {
    pub what: What,
    pub region: Rectangle<i32, BufferCoord>,
    pub full: Size<i32, BufferCoord>,
    pub cursor: bool,
}

pub enum Reply {
    Wlr {
        frame: ZwlrScreencopyFrameV1,
        with_damage: bool,
    },
    Ext {
        frame: Frame,
        session: SessionRef,
    },
}

pub struct Pending {
    pub reply: Reply,
    pub buffer: WlBuffer,
    pub target: Target,

    pub wait_damage: bool,
}

struct Tracked {
    session: Session,
    size: Size<i32, BufferCoord>,
    damage: Option<OutputDamageTracker>,
    canvas: Option<GlesRenderbuffer>,
}

pub struct Capture {
    pending: Vec<Pending>,
    sessions: Vec<Tracked>,
    ext: ImageCopyCaptureState,
    output_sources: OutputCaptureSourceState,
    toplevel_sources: ToplevelCaptureSourceState,
    wlr_seen: Vec<(ClientId, String, Instant)>,
    wlr_timer: bool,

    pub announced: Vec<String>,

    pub dma: Option<DmabufConstraints>,
}

struct Served(AtomicBool);

impl Capture {
    pub fn new(dh: &DisplayHandle) -> Capture {
        let f = crate::protocols::trusted;
        Capture {
            pending: Vec::new(),
            sessions: Vec::new(),
            ext: ImageCopyCaptureState::new_with_filter::<Rot, _>(dh, f),
            output_sources: OutputCaptureSourceState::new_with_filter::<Rot, _>(dh, f),
            toplevel_sources: ToplevelCaptureSourceState::new_with_filter::<Rot, _>(dh, f),
            wlr_seen: Vec::new(),
            wlr_timer: false,
            announced: Vec::new(),
            dma: None,
        }
    }

    pub fn push(&mut self, p: Pending, locked: bool) {
        if locked {
            fail(p.reply, CaptureFailureReason::Stopped);
            return;
        }
        let owner = p.buffer.client().map(|c| c.id());
        let held = self
            .pending
            .iter()
            .filter(|q| q.buffer.client().map(|c| c.id()) == owner)
            .count();
        if held >= PENDING_PER_CLIENT {
            fail(p.reply, CaptureFailureReason::Unknown);
            return;
        }
        self.pending.push(p);
    }

    pub fn forget_wlr(&mut self, frame: &ZwlrScreencopyFrameV1) {
        self.pending
            .retain(|p| !matches!(&p.reply, Reply::Wlr { frame: f, .. } if f == frame));
    }

    pub fn output_removed(&mut self, output: &Output) {
        let (gone, keep) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|p| p.target.what == What::Output(output.clone()));
        self.pending = keep;
        for p in gone {
            fail(p.reply, CaptureFailureReason::Stopped);
        }
    }

    pub fn programs(&self) -> Vec<String> {
        let now = Instant::now();
        let mut out: Vec<String> = self
            .sessions
            .iter()
            .filter_map(|t| t.session.client())
            .map(|c| crate::protocols::program(&c))
            .chain(
                self.wlr_seen
                    .iter()
                    .filter(|(_, _, at)| now.duration_since(*at) < WLR_RECENT)
                    .map(|(_, p, _)| p.clone()),
            )
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn expire_wlr(&mut self) -> bool {
        let now = Instant::now();
        self.wlr_seen
            .retain(|(_, _, at)| now.duration_since(*at) < WLR_RECENT);
        self.wlr_timer = !self.wlr_seen.is_empty();
        self.wlr_timer
    }

    pub fn lock_engaged(&mut self) {
        for p in std::mem::take(&mut self.pending) {
            fail(p.reply, CaptureFailureReason::Stopped);
        }
        self.sessions.clear();
    }
}

pub fn saw_wlr(c: &mut Core, client: Option<Client>) {
    let Some(client) = client else {
        return;
    };
    let id = client.id();
    let now = Instant::now();
    match c.capture.wlr_seen.iter_mut().find(|(i, _, _)| *i == id) {
        Some(e) => e.2 = now,
        None => c
            .capture
            .wlr_seen
            .push((id, crate::protocols::program(&client), now)),
    }
    if c.capture.wlr_timer {
        return;
    }
    c.capture.wlr_timer = true;
    let armed = c
        .handle
        .insert_source(Timer::from_duration(WLR_RECENT), |_, _, rot| {
            if rot.c.capture.expire_wlr() {
                TimeoutAction::ToDuration(WLR_RECENT)
            } else {
                TimeoutAction::Drop
            }
        });
    if let Err(e) = armed {
        c.capture.wlr_timer = false;
        debug!(error = %e.error, "capture indicator timer");
    }
}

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

fn fail(reply: Reply, reason: CaptureFailureReason) {
    match reply {
        Reply::Wlr { frame, .. } => frame.failed(),
        Reply::Ext { frame, .. } => frame.fail(reason),
    }
}

fn succeed(reply: Reply, target: &Target, damage: Damage, now: Duration) {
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
        Reply::Ext { frame, .. } => {
            let t = match &target.what {
                What::Output(o) => o.current_transform(),
                What::Window(_) => Transform::Normal,
            };
            let rects = match damage {
                Damage::Rects(r) => r,
                Damage::Full => vec![Rectangle::from_size(target.full)],
            };
            frame.success(t, rects, now);
        }
    }
}

pub fn output_size(o: &Output) -> Option<Size<i32, BufferCoord>> {
    let m = o.current_mode()?;
    Some(Size::from((m.size.w, m.size.h)))
}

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

fn serving_output(c: &Core, t: &Target) -> Option<Output> {
    match &t.what {
        What::Output(o) => Some(o.clone()),
        What::Window(id) => window_output(c, *id),
    }
}

pub fn serve(c: &mut Core, r: &mut GlesRenderer, output: &Output, damaged: bool) {
    if c.capture.pending.is_empty() {
        return;
    }
    if c.lock.is_locked() {
        c.capture.lock_engaged();
        return;
    }
    let mut todo = Vec::new();
    let mut keep = Vec::new();
    for p in std::mem::take(&mut c.capture.pending) {
        let mine = serving_output(c, &p.target).as_ref() == Some(output);
        if mine && (damaged || !p.wait_damage) {
            todo.push(p);
        } else {
            keep.push(p);
        }
    }
    c.capture.pending = keep;
    for p in todo {
        match render(c, r, &p) {
            Ok(Some((rendered, damage))) => finish_later(c, p, rendered, damage),
            Ok(None) => c.capture.pending.push(p),
            Err(e) => {
                debug!(error = %e, "capture failed");
                fail(p.reply, CaptureFailureReason::Unknown);
            }
        }
    }
}

enum Rendered {
    Dma(SyncPoint),

    Shm(GlesMapping, SyncPoint),
}

enum Damage {
    Full,
    Rects(Vec<Rectangle<i32, BufferCoord>>),
}

fn to_buffer(rects: &[Rectangle<i32, Physical>]) -> Vec<Rectangle<i32, BufferCoord>> {
    rects
        .iter()
        .map(|d| Rectangle::new((d.loc.x, d.loc.y).into(), (d.size.w, d.size.h).into()))
        .collect()
}

fn judge(
    found: Option<&Vec<Rectangle<i32, Physical>>>,
    fresh: bool,
    p: &Pending,
    transform: Transform,
) -> Option<Damage> {
    let found = found.map(|f| f.as_slice()).unwrap_or_default();
    if fresh || !p.wait_damage {
        return Some(Damage::Full);
    }
    if found.is_empty() {
        return None;
    }
    if transform != Transform::Normal {
        return Some(Damage::Full);
    }
    Some(Damage::Rects(to_buffer(found)))
}

struct Scene<'a, E> {
    elements: &'a [E],
    clear: crate::theme::Color,
    size: Size<i32, Physical>,
    scale: f64,
    transform: Transform,
}

fn render_session_shm<E>(
    c: &mut Core,
    r: &mut GlesRenderer,
    p: &Pending,
    sc: &Scene<'_, E>,
) -> Result<Option<Option<(Rendered, Damage)>>, String>
where
    E: smithay::backend::renderer::element::RenderElement<GlesRenderer>,
{
    let Reply::Ext { session, .. } = &p.reply else {
        return Ok(None);
    };
    let Some(tracked) = c
        .capture
        .sessions
        .iter_mut()
        .find(|t| t.session == *session)
    else {
        return Ok(None);
    };
    let fresh = tracked.damage.is_none() || tracked.canvas.is_none();
    if fresh {
        tracked.damage = Some(OutputDamageTracker::new(sc.size, sc.scale, sc.transform));
        tracked.canvas = Some(
            r.create_buffer(Fourcc::Xrgb8888, p.target.full)
                .map_err(|e| format!("offscreen buffer: {e:?}"))?,
        );
    }
    let (Some(dt), Some(canvas)) = (tracked.damage.as_mut(), tracked.canvas.as_mut()) else {
        return Ok(None);
    };
    let mut fb = r.bind(canvas).map_err(|e| format!("bind: {e:?}"))?;
    let age = usize::from(!fresh);
    let res = dt
        .render_output(r, &mut fb, age, sc.elements, sc.clear)
        .map_err(|e| format!("render: {e:?}"))?;
    let Some(damage) = judge(res.damage, fresh, p, sc.transform) else {
        return Ok(Some(None));
    };
    let sync = res.sync;
    let mapping = r
        .copy_framebuffer(&fb, p.target.region, Fourcc::Xrgb8888)
        .map_err(|e| format!("readback: {e:?}"))?;
    Ok(Some(Some((Rendered::Shm(mapping, sync), damage))))
}

fn session_damage<E: smithay::backend::renderer::element::Element>(
    c: &mut Core,
    p: &Pending,
    sc: &Scene<'_, E>,
) -> Option<Damage> {
    let Reply::Ext { session, .. } = &p.reply else {
        return Some(Damage::Full);
    };
    let Some(tracked) = c
        .capture
        .sessions
        .iter_mut()
        .find(|t| t.session == *session)
    else {
        return Some(Damage::Full);
    };
    let fresh = tracked.damage.is_none();
    let dt = tracked
        .damage
        .get_or_insert_with(|| OutputDamageTracker::new(sc.size, sc.scale, sc.transform));
    match dt.damage_output(1, sc.elements) {
        Ok((found, _)) => judge(found, fresh, p, sc.transform),
        Err(_) => Some(Damage::Full),
    }
}

fn render(
    c: &mut Core,
    r: &mut GlesRenderer,
    p: &Pending,
) -> Result<Option<(Rendered, Damage)>, String> {
    let (t, buffer) = (&p.target, &p.buffer);
    let mut elements = std::mem::take(&mut c.elements);
    let (clear, scale, transform) = match &t.what {
        What::Output(o) => (
            crate::render::output_elements(
                c,
                r,
                o,
                t.cursor,
                crate::render::Scene::Capture,
                &mut elements,
            ),
            o.current_scale().fractional_scale(),
            o.current_transform(),
        ),
        What::Window(id) => {
            let scale = window_scale(c, *id);
            crate::render::window_capture_elements(c, r, *id, scale, &mut elements);
            (crate::theme::CLEAR, scale, Transform::Normal)
        }
    };
    let sc = Scene {
        elements: &elements,
        clear,
        size: (t.full.w, t.full.h).into(),
        scale,
        transform,
    };
    let res = (|| {
        if let Ok(d) = smithay::wayland::dmabuf::get_dmabuf(buffer) {
            let Some(damage) = session_damage(c, p, &sc) else {
                return Ok(None);
            };
            let mut d = d.clone();
            let mut fb = r.bind(&mut d).map_err(|e| format!("bind dmabuf: {e:?}"))?;
            let mut dt = OutputDamageTracker::new(sc.size, sc.scale, sc.transform);
            let res = dt
                .render_output(r, &mut fb, 0, sc.elements, sc.clear)
                .map_err(|e| format!("render: {e:?}"))?;
            return Ok(Some((Rendered::Dma(res.sync), damage)));
        }
        if let Some(done) = render_session_shm(c, r, p, &sc)? {
            return Ok(done);
        }
        let mut rb: GlesRenderbuffer = r
            .create_buffer(Fourcc::Xrgb8888, t.full)
            .map_err(|e| format!("offscreen buffer: {e:?}"))?;
        let mut fb = r.bind(&mut rb).map_err(|e| format!("bind: {e:?}"))?;
        let mut dt = OutputDamageTracker::new(sc.size, sc.scale, sc.transform);
        let sync = dt
            .render_output(r, &mut fb, 0, sc.elements, sc.clear)
            .map_err(|e| format!("render: {e:?}"))?
            .sync;
        let mapping = r
            .copy_framebuffer(&fb, t.region, Fourcc::Xrgb8888)
            .map_err(|e| format!("readback: {e:?}"))?;
        Ok(Some((Rendered::Shm(mapping, sync), Damage::Full)))
    })();
    elements.clear();
    c.elements = elements;
    res
}

const FENCE_POLL: Duration = Duration::from_millis(2);

fn finish_later(c: &mut Core, p: Pending, rendered: Rendered, damage: Damage) {
    let sync = match &rendered {
        Rendered::Dma(s) | Rendered::Shm(_, s) => s.clone(),
    };
    let mut job = Some((p, rendered, damage));
    if sync.is_reached() {
        if let Some((p, rendered, damage)) = job.take() {
            c.handle
                .insert_idle(move |rot| complete(rot, p, rendered, damage));
        }
        return;
    }
    let res = match sync.export() {
        Some(fd) => c
            .handle
            .insert_source(
                Generic::new(fd, Interest::READ, Mode::OneShot),
                move |_, _, rot| {
                    if let Some((p, rendered, damage)) = job.take() {
                        complete(rot, p, rendered, damage);
                    }
                    Ok(PostAction::Remove)
                },
            )
            .map(drop)
            .map_err(|e| e.error),
        None => c
            .handle
            .insert_source(Timer::from_duration(FENCE_POLL), move |_, _, rot| {
                if !sync.is_reached() {
                    return TimeoutAction::ToDuration(FENCE_POLL);
                }
                if let Some((p, rendered, damage)) = job.take() {
                    complete(rot, p, rendered, damage);
                }
                TimeoutAction::Drop
            })
            .map(drop)
            .map_err(|e| e.error),
    };
    if let Err(e) = res {
        debug!(error = %e, "capture fence source");
    }
}

fn complete(rot: &mut Rot, p: Pending, rendered: Rendered, damage: Damage) {
    if rot.c.lock.is_locked() {
        fail(p.reply, CaptureFailureReason::Stopped);
        return;
    }
    let res = match rendered {
        Rendered::Dma(_) => Ok(()),
        Rendered::Shm(mapping, _) => {
            let rects = copy_rects(&p, &damage);
            rot.backend
                .with_renderer(|r| read_back(r, &mapping, &p.target, &p.buffer, &rects))
                .unwrap_or_else(|| Err("renderer gone".into()))
        }
    };
    match res {
        Ok(()) => {
            let now: Duration = rot.c.clock.now().into();
            succeed(p.reply, &p.target, damage, now);
        }
        Err(e) => {
            debug!(error = %e, "capture readback failed");
            fail(p.reply, CaptureFailureReason::Unknown);
        }
    }
}

fn copy_rects(p: &Pending, damage: &Damage) -> Vec<Rectangle<i32, BufferCoord>> {
    let whole = Rectangle::from_size(p.target.region.size);
    match (&p.reply, damage) {
        (Reply::Ext { frame, .. }, Damage::Rects(rects)) => rects
            .iter()
            .copied()
            .chain(frame.damage())
            .filter_map(|r| r.intersection(whole))
            .collect(),
        _ => vec![whole],
    }
}

fn read_back(
    r: &mut GlesRenderer,
    mapping: &GlesMapping,
    t: &Target,
    buffer: &WlBuffer,
    rects: &[Rectangle<i32, BufferCoord>],
) -> Result<(), String> {
    let pixels = r.map_texture(mapping).map_err(|e| format!("map: {e:?}"))?;
    let w = usize::try_from(t.region.size.w).map_err(|_| "negative width".to_string())?;
    let h = usize::try_from(t.region.size.h).map_err(|_| "negative height".to_string())?;
    let row = w.checked_mul(4).ok_or("row overflow")?;
    with_buffer_contents_mut(buffer, |ptr, len, b| {
        if !matches!(
            b.format,
            wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888
        ) {
            return Err("unsupported buffer format".to_string());
        }
        let stride = usize::try_from(b.stride).map_err(|_| "negative stride".to_string())?;
        let offset = usize::try_from(b.offset).map_err(|_| "negative offset".to_string())?;
        let width = usize::try_from(b.width).map_err(|_| "negative width".to_string())?;
        let height = usize::try_from(b.height).map_err(|_| "negative height".to_string())?;
        if width < w || height < h || stride < row {
            return Err("buffer smaller than the capture".to_string());
        }

        for rect in rects {
            let x0 = usize::try_from(rect.loc.x).unwrap_or(0).min(w);
            let x1 = usize::try_from(rect.loc.x + rect.size.w)
                .unwrap_or(0)
                .min(w);
            let y0 = usize::try_from(rect.loc.y).unwrap_or(0).min(h);
            let y1 = usize::try_from(rect.loc.y + rect.size.h)
                .unwrap_or(0)
                .min(h);
            let (a, b) = (x0 * 4, x1 * 4);
            for y in y0..y1 {
                let src = y
                    .checked_mul(row)
                    .and_then(|s| pixels.get(s + a..s + b))
                    .ok_or("readback outside the mapping")?;
                let dst = y
                    .checked_mul(stride)
                    .and_then(|o| o.checked_add(offset + a))
                    .ok_or("offset overflow")?;
                let end = dst.checked_add(src.len()).ok_or("offset overflow")?;
                if end > len {
                    return Err("buffer outside the pool".to_string());
                }
                #[expect(
                    unsafe_code,
                    reason = "dst..end lies inside the client's len-byte shm mapping (checked above); the client may write it concurrently, so it is written through a raw pointer and never borrowed as a slice"
                )]
                unsafe {
                    std::ptr::copy_nonoverlapping(src.as_ptr(), ptr.add(dst), src.len());
                }
            }
        }
        Ok(())
    })
    .map_err(|e| format!("shm access: {e:?}"))?
}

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

pub fn refresh(rot: &mut Rot) {
    let c = &mut rot.c;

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
            fail(p.reply, CaptureFailureReason::Stopped);
        }
    }
    if c.capture.sessions.is_empty() {
        return;
    }
    let mut sessions = std::mem::take(&mut c.capture.sessions);
    let mut resized = Vec::new();
    sessions.retain_mut(|s| {
        let Some(t) = source_target(c, &s.session.source(), false) else {
            return false;
        };
        if t.full != s.size {
            s.size = t.full;
            s.damage = None;
            s.canvas = None;
            s.session.update_constraints(constraints(c, t.full));
            resized.push(s.session.as_ref());
        }
        true
    });
    c.capture.sessions = sessions;
    if resized.is_empty() {
        return;
    }
    let (stale, keep): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut c.capture.pending)
        .into_iter()
        .partition(|p| matches!(&p.reply, Reply::Ext { session, .. } if resized.contains(session)));
    c.capture.pending = keep;
    for p in stale {
        fail(p.reply, CaptureFailureReason::BufferConstraints);
    }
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
        if self.c.lock.is_locked() {
            return;
        }
        let Some(t) = source_target(&self.c, &session.source(), false) else {
            return;
        };
        session
            .user_data()
            .insert_if_missing(|| Served(AtomicBool::new(false)));
        self.c.capture.sessions.push(Tracked {
            session,
            size: t.full,
            damage: None,
            canvas: None,
        });
    }

    fn session_destroyed(&mut self, session: SessionRef) {
        self.c.capture.sessions.retain(|t| t.session != session);
        self.c
            .capture
            .pending
            .retain(|p| !matches!(&p.reply, Reply::Ext { session: s, .. } if *s == session));
    }

    fn frame(&mut self, session: &SessionRef, frame: Frame) {
        if self.c.lock.is_locked() {
            frame.fail(CaptureFailureReason::Stopped);
            return;
        }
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
        self.c.capture.push(
            Pending {
                reply: Reply::Ext {
                    frame,
                    session: session.clone(),
                },
                buffer,
                target,
                wait_damage: !first,
            },
            false,
        );
        if first && let Some(e) = self.c.outputs.iter_mut().find(|e| e.output == output) {
            e.redraw.needed = true;
        }
        self.queue_redraw(&output);
    }

    fn frame_aborted(&mut self, frame: FrameRef) {
        self.c
            .capture
            .pending
            .retain(|p| !matches!(&p.reply, Reply::Ext { frame: f, .. } if *f == frame));
    }
}
