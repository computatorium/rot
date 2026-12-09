use std::cell::RefCell;
use std::collections::VecDeque;

use rot_ui::{Image, Waker, Wire, WlState};
use sctk::dispatch2::Dispatch2;
use sctk::reexports::client::protocol::wl_shm::Format;
use sctk::reexports::client::{Connection, QueueHandle, WEnum};
use sctk::reexports::protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1::{self as handle, ExtForeignToplevelHandleV1},
    ext_foreign_toplevel_list_v1::{self as list, ExtForeignToplevelListV1},
};
use sctk::reexports::protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
};
use sctk::reexports::protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1},
    ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
    ext_image_copy_capture_session_v1::{self as session, ExtImageCopyCaptureSessionV1},
};
use sctk::shm::Shm;
use sctk::shm::slot::{Buffer, SlotPool};
use smithay_client_toolkit as sctk;

use crate::Msg;
use crate::proto::Tracker;

const MAX_FRAME_BYTES: usize = 256 << 20;

pub struct ListUd;
pub struct HandleUd;
pub struct SourceMgrUd;
pub struct SourceUd;
pub struct CopyMgrUd;
pub struct SessionUd(u64);
pub struct FrameUd(u64);

pub struct Job {
    pub window: u64,
    pub identifier: String,
}

struct Active {
    window: u64,
    serial: u64,
    session: ExtImageCopyCaptureSessionV1,
    frame: Option<ExtImageCopyCaptureFrameV1>,
    size: (u32, u32),
    format: Option<Format>,
    buffer: Option<Buffer>,
}

struct Inner {
    list: Option<ExtForeignToplevelListV1>,
    handles: Vec<(ExtForeignToplevelHandleV1, String)>,
    sources: Option<ExtForeignToplevelImageCaptureSourceManagerV1>,
    copy: Option<ExtImageCopyCaptureManagerV1>,
    shm: Shm,
    qh: QueueHandle<WlState>,
    tx: Waker,
    queue: VecDeque<Job>,
    active: Option<Active>,
    pool: Option<SlotPool>,
    side: usize,
    serial: u64,
}

pub struct Previews(RefCell<Inner>);

impl Previews {
    pub fn bind(wire: &Wire<'_>, waker: Waker) -> Previews {
        let qh = wire.queue();
        let globals = wire.globals();
        let list = globals.bind(&qh, 1..=1, ListUd).ok();
        let sources = globals.bind(&qh, 1..=1, SourceMgrUd).ok();
        let copy = globals.bind(&qh, 1..=1, CopyMgrUd).ok();
        if list.is_none() || sources.is_none() || copy.is_none() {
            eprintln!(
                "rot-shell: window previews off: the compositor lacks ext-foreign-toplevel-list, ext-image-capture-source or ext-image-copy-capture"
            );
        }
        Previews(RefCell::new(Inner {
            list,
            handles: Vec::new(),
            sources,
            copy,
            shm: wire.shm(),
            qh,
            tx: waker,
            queue: VecDeque::new(),
            active: None,
            pool: None,
            side: 0,
            serial: 0,
        }))
    }

    pub fn enabled(&self) -> bool {
        let i = self.0.borrow();
        i.list.is_some() && i.sources.is_some() && i.copy.is_some()
    }

    pub fn request(&self, jobs: Vec<Job>, side: u32) {
        let mut i = self.0.borrow_mut();
        if !(i.list.is_some() && i.sources.is_some() && i.copy.is_some()) {
            return;
        }
        i.release();
        i.side = side as usize;
        i.queue = jobs.into();
        i.next();
    }

    pub fn close(&self) {
        self.0.borrow_mut().release();
    }
}

impl Inner {
    fn release(&mut self) {
        self.queue.clear();
        self.drop_active();
        self.pool = None;
    }

    fn drop_active(&mut self) {
        if let Some(a) = self.active.take() {
            if let Some(f) = a.frame {
                f.destroy();
            }
            a.session.destroy();
        }
    }

    fn next(&mut self) {
        self.drop_active();
        while let Some(job) = self.queue.pop_front() {
            let Some(handle) = self
                .handles
                .iter()
                .find(|(_, id)| *id == job.identifier)
                .map(|(h, _)| h.clone())
            else {
                continue;
            };
            let (Some(sources), Some(copy)) = (&self.sources, &self.copy) else {
                return;
            };
            self.serial += 1;
            let source = sources.create_source(&handle, &self.qh, SourceUd);
            let session =
                copy.create_session(&source, Options::empty(), &self.qh, SessionUd(self.serial));
            source.destroy();
            self.active = Some(Active {
                window: job.window,
                serial: self.serial,
                session,
                frame: None,
                size: (0, 0),
                format: None,
                buffer: None,
            });
            return;
        }
        self.pool = None;
    }

    fn start_frame(&mut self) {
        let Some(a) = self.active.as_mut() else {
            return;
        };
        if a.frame.is_some() {
            return;
        }
        let (w, h) = a.size;
        let (Some(format), Some(stride)) = (a.format, w.checked_mul(4)) else {
            return self.next();
        };
        let len = stride as usize * h as usize;
        if w == 0 || h == 0 || len > MAX_FRAME_BYTES {
            return self.next();
        }
        let (Ok(wi), Ok(hi), Ok(si)) = (i32::try_from(w), i32::try_from(h), i32::try_from(stride))
        else {
            return self.next();
        };
        if self.pool.is_none() {
            self.pool = SlotPool::new(len, &self.shm).ok();
        }
        let Some(pool) = self.pool.as_mut() else {
            return self.next();
        };
        let Ok((buffer, _)) = pool.create_buffer(wi, hi, si, format) else {
            return self.next();
        };
        let f = a.session.create_frame(&self.qh, FrameUd(a.serial));
        f.attach_buffer(buffer.wl_buffer());
        f.damage_buffer(0, 0, wi, hi);
        f.capture();
        a.buffer = Some(buffer);
        a.frame = Some(f);
    }

    fn ready(&mut self) {
        let Some(a) = self.active.as_mut() else {
            return;
        };
        let (w, h) = a.size;
        let (window, buffer) = (a.window, a.buffer.take());
        let image = buffer
            .zip(self.pool.as_mut())
            .and_then(|(b, p)| {
                b.canvas(p)
                    .map(|c| thumbnail(c, w as usize, h as usize, self.side))
            })
            .flatten();
        if let Some(image) = image {
            self.tx.send(Msg::Thumb(window, image));
        }
        self.next();
    }
}

fn span(i: usize, n: usize, total: usize) -> (usize, usize) {
    let from = i * total / n;
    (from, ((i + 1) * total / n).max(from + 1))
}

fn thumbnail(src: &[u8], w: usize, h: usize, side: usize) -> Option<Image> {
    let longest = w.max(h);
    let (tw, th) = if longest <= side || side == 0 {
        (w, h)
    } else {
        ((w * side / longest).max(1), (h * side / longest).max(1))
    };
    let stride = w.checked_mul(4)?;
    let mut out = Vec::with_capacity(tw * th * 4);
    for dy in 0..th {
        let (y0, y1) = span(dy, th, h);
        for dx in 0..tw {
            let (x0, x1) = span(dx, tw, w);
            let (mut b, mut g, mut r, mut n) = (0u32, 0u32, 0u32, 0u32);
            for row in src.chunks_exact(stride).skip(y0).take(y1 - y0) {
                for px in row.get(x0 * 4..x1 * 4)?.as_chunks::<4>().0 {
                    let [pb, pg, pr, _] = *px;
                    b += u32::from(pb);
                    g += u32::from(pg);
                    r += u32::from(pr);
                    n += 1;
                }
            }
            let n = n.max(1);
            out.extend_from_slice(&[(r / n) as u8, (g / n) as u8, (b / n) as u8, u8::MAX]);
        }
    }
    Image::from_rgba(u32::try_from(tw).ok()?, u32::try_from(th).ok()?, out).ok()
}

impl Dispatch2<ExtForeignToplevelListV1, WlState> for ListUd {
    fn event(
        &self,
        st: &mut WlState,
        _: &ExtForeignToplevelListV1,
        e: list::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let Some(shared) = st.extra::<Tracker>() else {
            return;
        };
        let mut i = shared.previews.0.borrow_mut();
        match e {
            list::Event::Toplevel { toplevel } => i.handles.push((toplevel, String::new())),
            list::Event::Finished => {
                i.list = None;
                i.release();
                i.handles.clear();
            }
            _ => {}
        }
    }

    sctk::reexports::client::event_created_child!(WlState, ExtForeignToplevelListV1, [
        list::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, HandleUd),
    ]);
}

impl Dispatch2<ExtForeignToplevelHandleV1, WlState> for HandleUd {
    fn event(
        &self,
        st: &mut WlState,
        h: &ExtForeignToplevelHandleV1,
        e: handle::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let Some(shared) = st.extra::<Tracker>() else {
            return;
        };
        let mut i = shared.previews.0.borrow_mut();
        match e {
            handle::Event::Identifier { identifier } => {
                if let Some(entry) = i.handles.iter_mut().find(|(x, _)| x == h) {
                    entry.1 = identifier;
                }
            }
            handle::Event::Closed => {
                i.handles.retain(|(x, _)| x != h);
                h.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch2<ExtForeignToplevelImageCaptureSourceManagerV1, WlState> for SourceMgrUd {
    fn event(
        &self,
        _: &mut WlState,
        _: &ExtForeignToplevelImageCaptureSourceManagerV1,
        _: <ExtForeignToplevelImageCaptureSourceManagerV1 as sctk::reexports::client::Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
    }
}

impl Dispatch2<ExtImageCaptureSourceV1, WlState> for SourceUd {
    fn event(
        &self,
        _: &mut WlState,
        _: &ExtImageCaptureSourceV1,
        _: <ExtImageCaptureSourceV1 as sctk::reexports::client::Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
    }
}

impl Dispatch2<ExtImageCopyCaptureManagerV1, WlState> for CopyMgrUd {
    fn event(
        &self,
        _: &mut WlState,
        _: &ExtImageCopyCaptureManagerV1,
        _: <ExtImageCopyCaptureManagerV1 as sctk::reexports::client::Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
    }
}

impl Dispatch2<ExtImageCopyCaptureSessionV1, WlState> for SessionUd {
    fn event(
        &self,
        st: &mut WlState,
        _: &ExtImageCopyCaptureSessionV1,
        e: session::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let Some(shared) = st.extra::<Tracker>() else {
            return;
        };
        let mut i = shared.previews.0.borrow_mut();
        let Some(a) = i.active.as_mut().filter(|a| a.serial == self.0) else {
            return;
        };
        match e {
            session::Event::BufferSize { width, height } => a.size = (width, height),
            session::Event::ShmFormat {
                format: WEnum::Value(f),
            } if matches!(f, Format::Xrgb8888 | Format::Argb8888)
                && (a.format.is_none() || f == Format::Xrgb8888) =>
            {
                a.format = Some(f);
            }
            session::Event::Done => i.start_frame(),
            session::Event::Stopped => i.next(),
            _ => {}
        }
    }
}

impl Dispatch2<ExtImageCopyCaptureFrameV1, WlState> for FrameUd {
    fn event(
        &self,
        st: &mut WlState,
        _: &ExtImageCopyCaptureFrameV1,
        e: frame::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let Some(shared) = st.extra::<Tracker>() else {
            return;
        };
        let mut i = shared.previews.0.borrow_mut();
        if i.active.as_ref().is_none_or(|a| a.serial != self.0) {
            return;
        }
        match e {
            frame::Event::Ready => i.ready(),
            frame::Event::Failed { .. } => i.next(),
            _ => {}
        }
    }
}
