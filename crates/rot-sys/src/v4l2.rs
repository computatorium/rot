const ENUM_LIMIT: u32 = 256;

use std::fmt;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::inotify::{self, Inotify};
use crate::poll;

const DEV: &str = "/dev";
const BUFFERS: u32 = 4;
const FAST_FPS: u32 = 30;

const CAP_CAPTURE: u32 = 0x0000_0001;
const CAP_META_CAPTURE: u32 = 0x0080_0000;
const CAP_STREAMING: u32 = 0x0400_0000;
const CAP_DEVICE_CAPS: u32 = 0x8000_0000;

const TYPE_CAPTURE: u32 = 1;
const MEMORY_MMAP: u32 = 1;
const FIELD_NONE: u32 = 1;
const FRAME_DISCRETE: u32 = 1;
const BUF_FLAG_ERROR: u32 = 0x40;
const QUANTIZATION_FULL: u32 = 1;
const SIZES: [(u32, u32); 8] = [
    (3840, 2160),
    (2560, 1440),
    (1920, 1080),
    (1280, 720),
    (960, 540),
    (800, 600),
    (640, 480),
    (320, 240),
];

const fn fourcc(s: &[u8; 4]) -> u32 {
    (s[0] as u32) | ((s[1] as u32) << 8) | ((s[2] as u32) << 16) | ((s[3] as u32) << 24)
}

const fn ioc(dir: libc::c_ulong, nr: libc::c_ulong, size: usize) -> libc::c_ulong {
    (dir << 30) | ((size as libc::c_ulong) << 16) | ((b'V' as libc::c_ulong) << 8) | nr
}

const READ: libc::c_ulong = 2;
const WRITE: libc::c_ulong = 1;

mod sealed {
    pub trait Plain: Copy {}
}

use sealed::Plain;

#[repr(C)]
#[derive(Clone, Copy)]
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FmtDesc {
    index: u32,
    kind: u32,
    flags: u32,
    description: [u8; 32],
    pixelformat: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Pix {
    width: u32,
    height: u32,
    pixelformat: u32,
    field: u32,
    bytesperline: u32,
    sizeimage: u32,
    colorspace: u32,
    private: u32,
    flags: u32,
    encoding: u32,
    quantization: u32,
    xfer_func: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Format {
    kind: u32,
    align: u32,
    pix: Pix,
    tail: [u8; 152],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RequestBuffers {
    count: u32,
    kind: u32,
    memory: u32,
    capabilities: u32,
    flags: u8,
    reserved: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TimeVal {
    sec: i64,
    usec: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Buffer {
    index: u32,
    kind: u32,
    bytesused: u32,
    flags: u32,
    field: u32,
    align: u32,
    timestamp: TimeVal,
    timecode: [u32; 4],
    sequence: u32,
    memory: u32,
    offset: u32,
    offset_pad: u32,
    length: u32,
    reserved2: u32,
    request_fd: u32,
    tail: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct StreamParm {
    kind: u32,
    capability: u32,
    capturemode: u32,
    numerator: u32,
    denominator: u32,
    extendedmode: u32,
    readbuffers: u32,
    reserved: [u32; 4],
    tail: [u8; 160],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameSize {
    index: u32,
    pixel_format: u32,
    kind: u32,
    width: u32,
    height: u32,
    rest: [u32; 4],
    reserved: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameInterval {
    index: u32,
    pixel_format: u32,
    width: u32,
    height: u32,
    kind: u32,
    numerator: u32,
    denominator: u32,
    rest: [u32; 4],
    reserved: [u32; 2],
}

macro_rules! plain {
    ($($t:ty),*) => { $(impl Plain for $t {})* };
}

plain!(
    Capability,
    FmtDesc,
    Format,
    RequestBuffers,
    Buffer,
    StreamParm,
    FrameSize,
    FrameInterval,
    libc::c_int
);

const _: () = assert!(size_of::<Capability>() == 104);
const _: () = assert!(size_of::<FmtDesc>() == 64);
const _: () = assert!(size_of::<Format>() == 208);
const _: () = assert!(size_of::<RequestBuffers>() == 20);
const _: () = assert!(size_of::<Buffer>() == 88);
const _: () = assert!(size_of::<StreamParm>() == 204);
const _: () = assert!(size_of::<FrameSize>() == 44);
const _: () = assert!(size_of::<FrameInterval>() == 52);

const QUERYCAP: libc::c_ulong = ioc(READ, 0, size_of::<Capability>());
const ENUM_FMT: libc::c_ulong = ioc(READ | WRITE, 2, size_of::<FmtDesc>());
const S_FMT: libc::c_ulong = ioc(READ | WRITE, 5, size_of::<Format>());
const REQBUFS: libc::c_ulong = ioc(READ | WRITE, 8, size_of::<RequestBuffers>());
const QUERYBUF: libc::c_ulong = ioc(READ | WRITE, 9, size_of::<Buffer>());
const QBUF: libc::c_ulong = ioc(READ | WRITE, 15, size_of::<Buffer>());
const DQBUF: libc::c_ulong = ioc(READ | WRITE, 17, size_of::<Buffer>());
const STREAMON: libc::c_ulong = ioc(WRITE, 18, size_of::<libc::c_int>());
const STREAMOFF: libc::c_ulong = ioc(WRITE, 19, size_of::<libc::c_int>());
const S_PARM: libc::c_ulong = ioc(READ | WRITE, 22, size_of::<StreamParm>());
const ENUM_FRAMESIZES: libc::c_ulong = ioc(READ | WRITE, 74, size_of::<FrameSize>());
const ENUM_FRAMEINTERVALS: libc::c_ulong = ioc(READ | WRITE, 75, size_of::<FrameInterval>());

#[derive(Debug)]
pub enum Error {
    Missing,
    Busy,
    Permission,
    NotCamera,
    NoFormat,
    Gone,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Missing => f.write_str("the camera is not there any more"),
            Error::Busy => f.write_str("another program is using the camera"),
            Error::Permission => f.write_str("this account may not use the camera"),
            Error::NotCamera => f.write_str("this device does not capture video"),
            Error::NoFormat => f.write_str("the camera offers no picture format Rot can read"),
            Error::Gone => f.write_str("the camera was unplugged"),
            Error::Io(e) => write!(f, "camera error: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        match e.raw_os_error() {
            Some(libc::ENOENT | libc::ENXIO) => Error::Missing,
            Some(libc::EBUSY) => Error::Busy,
            Some(libc::EACCES | libc::EPERM) => Error::Permission,
            Some(libc::ENODEV | libc::EIO | libc::EPIPE) => Error::Gone,
            _ => Error::Io(e),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pixel {
    Nv12,
    Yuyv,
    Mjpeg,
}

impl Pixel {
    const ALL: [Pixel; 3] = [Pixel::Nv12, Pixel::Yuyv, Pixel::Mjpeg];

    fn code(self) -> u32 {
        match self {
            Pixel::Mjpeg => fourcc(b"MJPG"),
            Pixel::Yuyv => fourcc(b"YUYV"),
            Pixel::Nv12 => fourcc(b"NV12"),
        }
    }

    fn of(code: u32) -> Option<Pixel> {
        Pixel::ALL.into_iter().find(|p| p.code() == code)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub pixel: Pixel,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Mode {
    pub fn pixels(self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub path: PathBuf,
    pub name: String,
    pub bus: String,
}

fn text(raw: &[u8]) -> String {
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(raw.get(..end).unwrap_or(&[]))
        .trim()
        .to_string()
}

#[allow(
    unsafe_code,
    reason = "ioctl with a request/argument pair of this module's plain structs"
)]
fn ioctl<T: Plain>(fd: BorrowedFd<'_>, request: libc::c_ulong, arg: &mut T) -> io::Result<()> {
    loop {
        let r = unsafe { libc::ioctl(fd.as_raw_fd(), request, std::ptr::from_mut(arg)) };
        if r >= 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

#[allow(
    unsafe_code,
    reason = "all-zero bytes are a valid value of every Plain struct"
)]
fn zeroed<T: Plain>() -> T {
    unsafe { std::mem::zeroed() }
}

fn open(path: &Path) -> Result<OwnedFd, Error> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    Ok(file.into())
}

fn capability(fd: BorrowedFd<'_>) -> Result<Capability, Error> {
    let mut cap: Capability = zeroed();
    ioctl(fd, QUERYCAP, &mut cap)?;
    let caps = if cap.capabilities & CAP_DEVICE_CAPS != 0 {
        cap.device_caps
    } else {
        cap.capabilities
    };
    if caps & CAP_CAPTURE == 0 || caps & CAP_META_CAPTURE != 0 || caps & CAP_STREAMING == 0 {
        return Err(Error::NotCamera);
    }
    Ok(cap)
}

fn video_nodes() -> Vec<PathBuf> {
    let mut nodes: Vec<(u32, PathBuf)> = std::fs::read_dir(DEV)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name();
            let n = name.to_str()?.strip_prefix("video")?.parse::<u32>().ok()?;
            Some((n, e.path()))
        })
        .collect();
    nodes.sort();
    nodes.into_iter().map(|(_, p)| p).collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub cameras: Vec<Info>,
    pub denied: Vec<PathBuf>,
}

pub fn list() -> Listing {
    let mut listing = Listing::default();
    for path in video_nodes() {
        let fd = match open(&path) {
            Ok(fd) => fd,
            Err(Error::Permission) => {
                listing.denied.push(path);
                continue;
            }
            Err(_) => continue,
        };
        let Ok(cap) = capability(fd.as_fd()) else {
            continue;
        };
        if modes_of(fd.as_fd()).is_empty() {
            continue;
        }
        listing.cameras.push(Info {
            path,
            name: text(&cap.card),
            bus: text(&cap.bus_info),
        });
    }
    listing
}

fn fps_of(fd: BorrowedFd<'_>, pixel: u32, width: u32, height: u32) -> u32 {
    let mut best = 0;
    for index in 0..ENUM_LIMIT {
        let mut iv: FrameInterval = zeroed();
        iv.index = index;
        iv.pixel_format = pixel;
        iv.width = width;
        iv.height = height;
        if ioctl(fd, ENUM_FRAMEINTERVALS, &mut iv).is_err() {
            break;
        }
        best = best.max(iv.denominator.checked_div(iv.numerator).unwrap_or(0));
        if iv.kind != FRAME_DISCRETE {
            break;
        }
    }
    best
}

fn frame_sizes(fd: BorrowedFd<'_>, pixel: u32) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for size in 0..ENUM_LIMIT {
        let mut s: FrameSize = zeroed();
        s.index = size;
        s.pixel_format = pixel;
        if ioctl(fd, ENUM_FRAMESIZES, &mut s).is_err() {
            break;
        }
        if s.kind == FRAME_DISCRETE {
            out.push((s.width, s.height));
            continue;
        }
        let (min_w, max_w) = (s.width, s.height);
        let [step_w, min_h, max_h, step_h] = s.rest;
        let (step_w, step_h) = (step_w.max(1), step_h.max(1));
        out.extend(SIZES.into_iter().filter(|(w, h)| {
            (min_w..=max_w).contains(w)
                && (min_h..=max_h).contains(h)
                && (w - min_w) % step_w == 0
                && (h - min_h) % step_h == 0
        }));
        break;
    }
    out
}

fn modes_of(fd: BorrowedFd<'_>) -> Vec<Mode> {
    let mut out = Vec::new();
    for index in 0..ENUM_LIMIT {
        let mut d: FmtDesc = zeroed();
        d.index = index;
        d.kind = TYPE_CAPTURE;
        if ioctl(fd, ENUM_FMT, &mut d).is_err() {
            break;
        }
        let Some(pixel) = Pixel::of(d.pixelformat) else {
            continue;
        };
        for (width, height) in frame_sizes(fd, d.pixelformat) {
            let fps = fps_of(fd, d.pixelformat, width, height);
            if fps > 0 {
                out.push(Mode {
                    pixel,
                    width,
                    height,
                    fps,
                });
            }
        }
    }
    out
}

pub fn modes(path: &Path) -> Result<Vec<Mode>, Error> {
    let fd = open(path)?;
    capability(fd.as_fd())?;
    Ok(modes_of(fd.as_fd()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    Best,
    Size(u32, u32),
}

pub fn choose(modes: &[Mode], want: Want) -> Option<Mode> {
    let sized: Vec<Mode> = match want {
        Want::Best => modes.to_vec(),
        Want::Size(w, h) => modes
            .iter()
            .copied()
            .filter(|m| (m.width, m.height) == (w, h))
            .collect(),
    };
    let pool = if sized.is_empty() { modes } else { &sized };
    let fast: Vec<Mode> = pool.iter().copied().filter(|m| m.fps >= FAST_FPS).collect();
    let pool = if fast.is_empty() { pool } else { &fast };
    pool.iter()
        .copied()
        .max_by_key(|m| (m.pixels(), m.pixel, m.fps))
}

struct Map {
    ptr: *mut libc::c_void,
    len: usize,
}

#[allow(
    unsafe_code,
    reason = "the mapping is owned and only read while the buffer is dequeued"
)]
unsafe impl Send for Map {}

impl Map {
    #[allow(
        unsafe_code,
        reason = "mmap of a V4L2 buffer at the offset the driver reported"
    )]
    fn new(fd: BorrowedFd<'_>, len: usize, offset: u64) -> io::Result<Map> {
        let ptr = unsafe {
            rustix::mm::mmap(
                std::ptr::null_mut(),
                len,
                rustix::mm::ProtFlags::READ | rustix::mm::ProtFlags::WRITE,
                rustix::mm::MapFlags::SHARED,
                fd,
                offset,
            )
        }?;
        Ok(Map { ptr, len })
    }

    #[allow(
        unsafe_code,
        reason = "reads a mapping this struct owns, clamped to its length"
    )]
    fn bytes(&self, used: usize) -> &[u8] {
        let n = used.min(self.len);
        unsafe { std::slice::from_raw_parts(self.ptr.cast::<u8>(), n) }
    }
}

impl Drop for Map {
    #[allow(unsafe_code, reason = "unmaps the mapping this struct owns")]
    fn drop(&mut self) {
        let _ = unsafe { rustix::mm::munmap(self.ptr, self.len) };
    }
}

pub struct Stream {
    fd: OwnedFd,
    maps: Vec<Map>,
    mode: Mode,
    stride: u32,
    full_range: bool,
    on: bool,
}

impl Stream {
    pub fn open(path: &Path, want: Want) -> Result<Stream, Error> {
        let fd = open(path)?;
        capability(fd.as_fd())?;
        let mode = choose(&modes_of(fd.as_fd()), want).ok_or(Error::NoFormat)?;
        let mut fmt: Format = zeroed();
        fmt.kind = TYPE_CAPTURE;
        fmt.pix.width = mode.width;
        fmt.pix.height = mode.height;
        fmt.pix.pixelformat = mode.pixel.code();
        fmt.pix.field = FIELD_NONE;
        ioctl(fd.as_fd(), S_FMT, &mut fmt)?;
        let pixel = Pixel::of(fmt.pix.pixelformat).ok_or(Error::NoFormat)?;
        let mut parm: StreamParm = zeroed();
        parm.kind = TYPE_CAPTURE;
        parm.numerator = 1;
        parm.denominator = mode.fps;
        let _ = ioctl(fd.as_fd(), S_PARM, &mut parm);
        let mut req: RequestBuffers = zeroed();
        req.count = BUFFERS;
        req.kind = TYPE_CAPTURE;
        req.memory = MEMORY_MMAP;
        ioctl(fd.as_fd(), REQBUFS, &mut req)?;
        let mut stream = Stream {
            fd,
            maps: Vec::new(),
            mode: Mode {
                pixel,
                width: fmt.pix.width,
                height: fmt.pix.height,
                fps: mode.fps,
            },
            stride: fmt.pix.bytesperline,
            full_range: fmt.pix.quantization == QUANTIZATION_FULL,
            on: false,
        };
        for index in 0..req.count {
            let mut buf = stream.buffer(index);
            ioctl(stream.fd.as_fd(), QUERYBUF, &mut buf)?;
            let len = buf.length as usize;
            stream
                .maps
                .push(Map::new(stream.fd.as_fd(), len, u64::from(buf.offset))?);
            ioctl(stream.fd.as_fd(), QBUF, &mut buf)?;
        }
        let mut kind = TYPE_CAPTURE as libc::c_int;
        ioctl(stream.fd.as_fd(), STREAMON, &mut kind)?;
        stream.on = true;
        Ok(stream)
    }

    fn buffer(&self, index: u32) -> Buffer {
        let mut buf: Buffer = zeroed();
        buf.index = index;
        buf.kind = TYPE_CAPTURE;
        buf.memory = MEMORY_MMAP;
        buf
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn stride(&self) -> u32 {
        self.stride
    }

    pub fn full_range(&self) -> bool {
        self.full_range
    }

    pub fn grab(&mut self, wait: Duration, into: &mut Vec<u8>) -> Result<bool, Error> {
        let mut entries = [poll::Entry::new(self.fd.as_fd(), poll::Interest::Readable)];
        if poll::wait(&mut entries, Some(wait))? == 0 {
            return Ok(false);
        }
        let mut buf = self.buffer(0);
        match ioctl(self.fd.as_fd(), DQBUF, &mut buf) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        let good = buf.flags & BUF_FLAG_ERROR == 0;
        into.clear();
        if good && let Some(map) = self.maps.get(buf.index as usize) {
            into.extend_from_slice(map.bytes(buf.bytesused as usize));
        }
        ioctl(self.fd.as_fd(), QBUF, &mut buf)?;
        Ok(good)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if self.on {
            let mut kind = TYPE_CAPTURE as libc::c_int;
            let _ = ioctl(self.fd.as_fd(), STREAMOFF, &mut kind);
        }
        self.maps.clear();
        let mut req: RequestBuffers = zeroed();
        req.kind = TYPE_CAPTURE;
        req.memory = MEMORY_MMAP;
        let _ = ioctl(self.fd.as_fd(), REQBUFS, &mut req);
    }
}

pub struct Plug {
    inotify: Inotify,
}

impl Plug {
    pub fn new() -> io::Result<Plug> {
        let inotify = Inotify::new()?;
        inotify.add_watch(
            Path::new(DEV),
            inotify::CREATE | inotify::DELETE | inotify::ATTRIB,
        )?;
        Ok(Plug { inotify })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.inotify.fd()
    }

    pub fn changed(&self) -> bool {
        let mut buf = [0u8; 4096];
        let mut any = false;
        loop {
            let n = self.inotify.read(&mut buf);
            if n == 0 {
                return any;
            }
            let events = inotify::parse_events(buf.get(..n).unwrap_or(&[]));
            any |= events.iter().any(|e| {
                e.name
                    .as_ref()
                    .is_some_and(|n| n.to_string_lossy().starts_with("video"))
            });
        }
    }
}
