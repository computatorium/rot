use std::time::{Duration, Instant};

use sctk::dispatch2::Dispatch2;
use sctk::foreign_toplevel_list::{ForeignToplevelList, ForeignToplevelListHandler};
use sctk::output::{OutputHandler, OutputState};
use sctk::reexports::client::globals::registry_queue_init;
use sctk::reexports::client::protocol::wl_output::{Transform, WlOutput};
use sctk::reexports::client::protocol::wl_shm::Format;
use sctk::reexports::client::{Connection, EventQueue, Proxy, QueueHandle, WEnum};
use sctk::reexports::protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1;
use sctk::reexports::protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
};
use sctk::reexports::protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1},
    ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
    ext_image_copy_capture_session_v1::{self as session, ExtImageCopyCaptureSessionV1},
};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use sctk::shm::slot::{Buffer, SlotPool};
use sctk::shm::{Shm, ShmHandler};
use smithay_client_toolkit as sctk;

const ANSWER: Duration = Duration::from_secs(5);
const MAX_FRAME_BYTES: usize = 1 << 30;

#[derive(Debug, thiserror::Error)]
pub enum GrabError {
    #[error("cannot connect to the Wayland display: {0}")]
    Connect(String),
    #[error("the compositor does not offer {0}")]
    Missing(&'static str),
    #[error("there is no screen named {0}")]
    NoScreen(String),
    #[error("the window is gone")]
    NoWindow,
    #[error("the compositor refused the capture: {0}")]
    Refused(String),
    #[error("the compositor did not deliver the picture in time")]
    Timeout,
    #[error("Wayland: {0}")]
    Wayland(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Screen(String),
    Window(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Raw<'a> {
    pub bgrx: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub transform: Transform,
}

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Negotiating,
    Capturing,
    Ready,
    Failed(String),
}

struct Job {
    source: Source,
    session: ExtImageCopyCaptureSessionV1,
    size: (u32, u32),
    format: Option<Format>,
    frame: Option<ExtImageCopyCaptureFrameV1>,
    buffer: Option<Buffer>,
    transform: Transform,
    phase: Phase,
    resized: bool,
    fresh: bool,
    waiting: bool,
}

pub struct St {
    registry: RegistryState,
    outputs: OutputState,
    shm: Shm,
    toplevels: ForeignToplevelList,
    pool: Option<SlotPool>,
    jobs: Vec<Job>,
}

pub struct Grabber {
    conn: Connection,
    queue: EventQueue<St>,
    qh: QueueHandle<St>,
    st: St,
    copy: ExtImageCopyCaptureManagerV1,
    by_output: ExtOutputImageCaptureSourceManagerV1,
    by_toplevel: Option<ExtForeignToplevelImageCaptureSourceManagerV1>,
}

pub struct Unit;
pub struct JobUd(usize);

impl Grabber {
    pub fn connect(windows: bool) -> Result<Grabber, GrabError> {
        let conn = Connection::connect_to_env().map_err(|e| GrabError::Connect(e.to_string()))?;
        let (globals, mut queue) =
            registry_queue_init::<St>(&conn).map_err(|e| GrabError::Connect(e.to_string()))?;
        let qh = queue.handle();
        let shm = Shm::bind(&globals, &qh).map_err(|_| GrabError::Missing("wl_shm"))?;
        let copy = globals
            .bind(&qh, 1..=1, Unit)
            .map_err(|_| GrabError::Missing("ext-image-copy-capture"))?;
        let by_output = globals
            .bind(&qh, 1..=1, Unit)
            .map_err(|_| GrabError::Missing("ext-image-capture-source"))?;
        let by_toplevel = if windows {
            Some(
                globals
                    .bind(&qh, 1..=1, Unit)
                    .map_err(|_| GrabError::Missing("ext-foreign-toplevel-image-capture-source"))?,
            )
        } else {
            None
        };
        let mut st = St {
            registry: RegistryState::new(&globals),
            outputs: OutputState::new(&globals, &qh),
            shm,
            toplevels: ForeignToplevelList::new(&globals, &qh),
            pool: None,
            jobs: Vec::new(),
        };
        for _ in 0..2 {
            queue
                .roundtrip(&mut st)
                .map_err(|e| GrabError::Wayland(e.to_string()))?;
        }
        Ok(Grabber {
            conn,
            queue,
            qh,
            st,
            copy,
            by_output,
            by_toplevel,
        })
    }

    fn output(&self, name: &str) -> Option<WlOutput> {
        self.st
            .outputs
            .outputs()
            .find(|o| self.st.outputs.info(o).and_then(|i| i.name).as_deref() == Some(name))
    }

    fn toplevel(&self, identifier: &str) -> Option<ExtForeignToplevelHandleV1> {
        let list = &self.st.toplevels;
        list.toplevels()
            .iter()
            .find(|h| list.info(h).is_some_and(|i| i.identifier == identifier))
            .cloned()
    }

    fn start(&mut self, source: Source, cursor: bool) -> Result<(), GrabError> {
        let capture_source: ExtImageCaptureSourceV1 = match &source {
            Source::Screen(name) => {
                let o = self
                    .output(name)
                    .ok_or_else(|| GrabError::NoScreen(name.clone()))?;
                self.by_output.create_source(&o, &self.qh, Unit)
            }
            Source::Window(id) => {
                let h = self.toplevel(id).ok_or(GrabError::NoWindow)?;
                let m = self.by_toplevel.as_ref().ok_or(GrabError::Missing(
                    "ext-foreign-toplevel-image-capture-source",
                ))?;
                m.create_source(&h, &self.qh, Unit)
            }
        };
        let options = if cursor {
            Options::PaintCursors
        } else {
            Options::empty()
        };
        let session = self.copy.create_session(
            &capture_source,
            options,
            &self.qh,
            JobUd(self.st.jobs.len()),
        );
        capture_source.destroy();
        self.st.jobs.push(Job {
            source,
            session,
            size: (0, 0),
            format: None,
            frame: None,
            buffer: None,
            transform: Transform::Normal,
            phase: Phase::Negotiating,
            resized: false,
            fresh: false,
            waiting: false,
        });
        Ok(())
    }

    fn pump(&mut self, deadline: Instant) -> Result<(), GrabError> {
        let wl = |e: &dyn std::fmt::Display| GrabError::Wayland(e.to_string());
        self.queue.flush().map_err(|e| wl(&e))?;
        self.queue
            .dispatch_pending(&mut self.st)
            .map_err(|e| wl(&e))?;
        let Some(guard) = self.queue.prepare_read() else {
            return Ok(());
        };
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(GrabError::Timeout);
        }
        let ready = {
            let fd = guard.connection_fd();
            let mut entries = [rot_sys::poll::Entry::new(
                fd,
                rot_sys::poll::Interest::Readable,
            )];
            rot_sys::poll::wait(&mut entries, Some(left)).map_err(|e| wl(&e))?;
            entries.iter().any(rot_sys::poll::Entry::ready)
        };
        if ready {
            guard.read().map_err(|e| wl(&e))?;
        } else {
            drop(guard);
        }
        self.queue
            .dispatch_pending(&mut self.st)
            .map_err(|e| wl(&e))?;
        Ok(())
    }

    fn settle(&mut self) -> Result<(), GrabError> {
        let deadline = Instant::now() + ANSWER;
        while self
            .st
            .jobs
            .iter()
            .any(|j| matches!(j.phase, Phase::Negotiating | Phase::Capturing))
        {
            if let Err(e) = self.pump(deadline) {
                self.drop_jobs();
                return Err(e);
            }
        }
        Ok(())
    }

    fn drop_jobs(&mut self) {
        for j in self.st.jobs.drain(..) {
            if let Some(f) = j.frame {
                f.destroy();
            }
            j.session.destroy();
        }
        let _ = self.conn.flush();
    }

    fn take(&mut self, i: usize) -> Result<Pixels, GrabError> {
        let job = self
            .st
            .jobs
            .get(i)
            .ok_or_else(|| GrabError::Refused("lost the capture".into()))?;
        if let Phase::Failed(why) = &job.phase {
            return Err(GrabError::Refused(why.clone()));
        }
        let (Some(buffer), Some(pool)) = (job.buffer.as_ref(), self.st.pool.as_mut()) else {
            return Err(GrabError::Refused("no picture".into()));
        };
        let (w, h) = job.size;
        let canvas = buffer
            .canvas(pool)
            .ok_or_else(|| GrabError::Refused("the picture is still in use".into()))?;
        upright(Raw {
            bgrx: canvas,
            width: w,
            height: h,
            stride: w as usize * 4,
            transform: job.transform,
        })
        .ok_or_else(|| GrabError::Refused("the picture has the wrong size".into()))
    }

    pub fn shoot(
        &mut self,
        sources: &[Source],
        cursor: bool,
    ) -> Result<Vec<(Source, Pixels)>, GrabError> {
        self.drop_jobs();
        for s in sources {
            self.start(s.clone(), cursor)?;
        }
        self.settle()?;
        let mut out = Vec::with_capacity(sources.len());
        for i in 0..self.st.jobs.len() {
            let px = self.take(i)?;
            if let Some(j) = self.st.jobs.get(i) {
                out.push((j.source.clone(), px));
            }
        }
        self.drop_jobs();
        Ok(out)
    }

    pub fn stream(mut self, source: Source, cursor: bool) -> Result<Stream, GrabError> {
        self.drop_jobs();
        self.start(source, cursor)?;
        Ok(Stream { g: self })
    }
}

pub struct Stream {
    g: Grabber,
}

pub enum Next {
    Frame,
    Idle,
    Ended(String),
}

impl Stream {
    pub fn next(&mut self, wait: Duration, mut on: impl FnMut(Raw<'_>)) -> Next {
        let deadline = Instant::now() + wait;
        match self.g.pump(deadline) {
            Ok(()) | Err(GrabError::Timeout) => {}
            Err(e) => return Next::Ended(e.to_string()),
        }
        let Some(job) = self.g.st.jobs.first_mut() else {
            return Next::Ended("the capture ended".into());
        };
        match &job.phase {
            Phase::Failed(why) => Next::Ended(why.clone()),
            Phase::Negotiating | Phase::Capturing => Next::Idle,
            Phase::Ready => {
                let (w, h) = job.size;
                if let (Some(b), Some(pool)) = (job.buffer.as_ref(), self.g.st.pool.as_mut())
                    && let Some(c) = b.canvas(pool)
                {
                    on(Raw {
                        bgrx: c,
                        width: w,
                        height: h,
                        stride: w as usize * 4,
                        transform: job.transform,
                    });
                }
                job.phase = Phase::Capturing;
                capture_into(&self.g.qh, job, 0);
                Next::Frame
            }
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.g.drop_jobs();
    }
}

fn capture_into(qh: &QueueHandle<St>, job: &mut Job, index: usize) {
    let (Some(buffer), w, h) = (job.buffer.as_ref(), job.size.0, job.size.1) else {
        return;
    };
    let (Ok(wi), Ok(hi)) = (i32::try_from(w), i32::try_from(h)) else {
        return;
    };
    if let Some(f) = job.frame.take() {
        f.destroy();
    }
    let f = job.session.create_frame(qh, JobUd(index));
    f.attach_buffer(buffer.wl_buffer());
    if std::mem::take(&mut job.fresh) {
        f.damage_buffer(0, 0, wi, hi);
    }
    f.capture();
    job.waiting = true;
    job.frame = Some(f);
}

fn map_pixel(t: Transform, x: u32, y: u32, w: u32, h: u32) -> (u32, u32) {
    let (x1, y1) = (w.saturating_sub(1), h.saturating_sub(1));
    match t {
        Transform::_90 => (y1 - y.min(y1), x),
        Transform::_180 => (x1 - x.min(x1), y1 - y.min(y1)),
        Transform::_270 => (y, x1 - x.min(x1)),
        Transform::Flipped => (x1 - x.min(x1), y),
        Transform::Flipped90 => (y, x),
        Transform::Flipped180 => (x, y1 - y.min(y1)),
        Transform::Flipped270 => (y1 - y.min(y1), x1 - x.min(x1)),
        _ => (x, y),
    }
}

fn invert(t: Transform) -> Transform {
    match t {
        Transform::_90 => Transform::_270,
        Transform::_270 => Transform::_90,
        Transform::Flipped90 => Transform::Flipped270,
        Transform::Flipped270 => Transform::Flipped90,
        other => other,
    }
}

pub fn turned(t: Transform) -> bool {
    matches!(
        t,
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
    )
}

pub fn upright(raw: Raw<'_>) -> Option<Pixels> {
    let (w, h) = (raw.width, raw.height);
    let row = w as usize * 4;
    if raw.stride < row || raw.bgrx.len() < raw.stride * h as usize {
        return None;
    }
    let (lw, lh) = if turned(raw.transform) {
        (h, w)
    } else {
        (w, h)
    };
    let mut rgba = Vec::with_capacity(lw as usize * lh as usize * 4);
    if matches!(raw.transform, Transform::Normal) {
        for line in raw.bgrx.chunks(raw.stride).take(h as usize) {
            for p in line.get(..row)?.as_chunks::<4>().0 {
                rgba.extend_from_slice(&[p[2], p[1], p[0], u8::MAX]);
            }
        }
        return Some(Pixels {
            width: lw,
            height: lh,
            rgba,
        });
    }
    let inv = invert(raw.transform);
    for y in 0..lh {
        for x in 0..lw {
            let (bx, by) = map_pixel(inv, x, y, lw, lh);
            let at = by as usize * raw.stride + bx as usize * 4;
            let p = raw.bgrx.get(at..at + 4)?;
            rgba.extend_from_slice(&[*p.get(2)?, *p.get(1)?, *p.first()?, u8::MAX]);
        }
    }
    Some(Pixels {
        width: lw,
        height: lh,
        rgba,
    })
}

impl St {
    fn negotiated(&mut self, i: usize, qh: &QueueHandle<St>) {
        let Some(job) = self.jobs.get_mut(i) else {
            return;
        };
        let resized = std::mem::take(&mut job.resized);
        if job.phase == Phase::Ready && resized {
            job.phase = Phase::Negotiating;
        }
        if job.phase != Phase::Negotiating && !resized {
            return;
        }
        let (w, h) = job.size;
        let Some(format) = job.format else {
            job.phase = Phase::Failed("no shared memory format in common".into());
            return;
        };
        let len = (w as usize).saturating_mul(4).saturating_mul(h as usize);
        if w == 0 || h == 0 || len > MAX_FRAME_BYTES {
            job.phase = Phase::Failed("the picture size is out of range".into());
            return;
        }
        let (Ok(wi), Ok(hi), Ok(si)) = (
            i32::try_from(w),
            i32::try_from(h),
            i32::try_from(w.saturating_mul(4)),
        ) else {
            job.phase = Phase::Failed("the picture size is out of range".into());
            return;
        };
        if self.pool.is_none() {
            match SlotPool::new(len, &self.shm) {
                Ok(p) => self.pool = Some(p),
                Err(e) => {
                    job.phase = Phase::Failed(format!("shared memory: {e}"));
                    return;
                }
            }
        }
        let Some(pool) = self.pool.as_mut() else {
            return;
        };
        match pool.create_buffer(wi, hi, si, format) {
            Ok((buffer, _)) => {
                job.buffer = Some(buffer);
                job.fresh = true;
            }
            Err(e) => {
                job.phase = Phase::Failed(format!("shared memory: {e}"));
                return;
            }
        }
        if job.phase == Phase::Negotiating || (job.phase == Phase::Capturing && !job.waiting) {
            job.phase = Phase::Capturing;
            capture_into(qh, job, i);
        }
    }
}

impl ProvidesRegistryState for St {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }

    sctk::registry_handlers![OutputState];
}

impl OutputHandler for St {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
}

impl ShmHandler for St {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ForeignToplevelListHandler for St {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelList {
        &mut self.toplevels
    }

    fn new_toplevel(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: ExtForeignToplevelHandleV1,
    ) {
    }

    fn update_toplevel(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: ExtForeignToplevelHandleV1,
    ) {
    }

    fn toplevel_closed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: ExtForeignToplevelHandleV1,
    ) {
    }
}

sctk::delegate_registry!(St);
sctk::delegate_dispatch2!(St);

impl Dispatch2<ExtImageCopyCaptureManagerV1, St> for Unit {
    fn event(
        &self,
        _: &mut St,
        _: &ExtImageCopyCaptureManagerV1,
        _: <ExtImageCopyCaptureManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<St>,
    ) {
    }
}

impl Dispatch2<ExtOutputImageCaptureSourceManagerV1, St> for Unit {
    fn event(
        &self,
        _: &mut St,
        _: &ExtOutputImageCaptureSourceManagerV1,
        _: <ExtOutputImageCaptureSourceManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<St>,
    ) {
    }
}

impl Dispatch2<ExtForeignToplevelImageCaptureSourceManagerV1, St> for Unit {
    fn event(
        &self,
        _: &mut St,
        _: &ExtForeignToplevelImageCaptureSourceManagerV1,
        _: <ExtForeignToplevelImageCaptureSourceManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<St>,
    ) {
    }
}

impl Dispatch2<ExtImageCaptureSourceV1, St> for Unit {
    fn event(
        &self,
        _: &mut St,
        _: &ExtImageCaptureSourceV1,
        _: <ExtImageCaptureSourceV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<St>,
    ) {
    }
}

impl Dispatch2<ExtImageCopyCaptureSessionV1, St> for JobUd {
    fn event(
        &self,
        st: &mut St,
        _: &ExtImageCopyCaptureSessionV1,
        e: session::Event,
        _: &Connection,
        qh: &QueueHandle<St>,
    ) {
        let Some(job) = st.jobs.get_mut(self.0) else {
            return;
        };
        match e {
            session::Event::BufferSize { width, height } => {
                if job.size != (width, height) && job.phase != Phase::Negotiating {
                    job.resized = true;
                }
                job.size = (width, height);
            }
            session::Event::ShmFormat {
                format: WEnum::Value(f),
            } if matches!(f, Format::Xrgb8888 | Format::Argb8888)
                && (job.format.is_none() || f == Format::Xrgb8888) =>
            {
                job.format = Some(f);
            }
            session::Event::Done => st.negotiated(self.0, qh),
            session::Event::Stopped if job.phase != Phase::Ready => {
                job.phase = Phase::Failed("the capture was stopped".into());
            }
            _ => {}
        }
    }
}

impl Dispatch2<ExtImageCopyCaptureFrameV1, St> for JobUd {
    fn event(
        &self,
        st: &mut St,
        _: &ExtImageCopyCaptureFrameV1,
        e: frame::Event,
        _: &Connection,
        qh: &QueueHandle<St>,
    ) {
        let Some(job) = st.jobs.get_mut(self.0) else {
            return;
        };
        match e {
            frame::Event::Transform {
                transform: WEnum::Value(t),
            } => job.transform = t,
            frame::Event::Ready => {
                job.waiting = false;
                job.phase = Phase::Ready;
            }
            frame::Event::Failed { reason }
                if (job.fresh || job.resized)
                    && reason != WEnum::Value(frame::FailureReason::Stopped) =>
            {
                job.waiting = false;
                job.phase = Phase::Capturing;
                if !job.resized {
                    capture_into(qh, job, self.0);
                }
            }
            frame::Event::Failed { reason } => {
                job.waiting = false;
                let why = match reason {
                    WEnum::Value(frame::FailureReason::Stopped) => "the capture was stopped",
                    WEnum::Value(frame::FailureReason::BufferConstraints) => {
                        "the buffer did not fit the source"
                    }
                    _ => "the compositor could not capture",
                };
                job.phase = Phase::Failed(why.into());
            }
            _ => {}
        }
    }
}
