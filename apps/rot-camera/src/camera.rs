use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use rot_capture::encode::{self, Crop, Hw, Input, PixelFormat, Plan};
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Feed};
use rot_sys::v4l2::{self, Mode, Stream, Want};
use rot_ui::{Image, Waker};

use crate::decode::{self, Raw};
use crate::filters::{self, Ctx, FILTERS, Filter, Glyphs, Raster};
use crate::glyphs::Typeface;

const PREVIEW_WIDTH: usize = 1280;
const TILE_WIDTH: usize = 192;
const TILE_TICK: Duration = Duration::from_millis(90);
const TILE_BATCH: usize = 3;
const GRAB_WAIT: Duration = Duration::from_millis(100);
const WRITE_DEADLINE: Duration = Duration::from_secs(1);
const FINISH_GRACE: Duration = Duration::from_secs(10);
const PROBATION: Duration = Duration::from_millis(1500);
const BAD_FRAMES: u32 = 45;
const SETTLE_FRAMES: u32 = 8;
const SETTLE_LIMIT: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub filter: Option<&'static Filter>,
    pub strength: f32,
    pub mirror: bool,
}

pub struct Opened(pub Result<Mode, v4l2::Error>);
pub struct Preview(pub Image);
pub struct Tiles(pub Vec<(usize, Image)>);
pub struct Lost(pub String);
pub struct Recorded(pub Result<Clip, String>);

#[derive(Clone, Debug)]
pub struct Clip {
    pub path: PathBuf,
    pub seconds: u64,
    pub size_bytes: u64,
}

pub struct Recording {
    pub plan: Plan,
    pub path: PathBuf,
}

enum Command {
    Record(Recording),
    Stop,
}

struct Shared {
    look: Mutex<Look>,
    still: Mutex<Option<Arc<Raster>>>,
    tiny: Mutex<Option<Arc<Raster>>>,
    tiles_on: AtomicBool,
    mailbox: Mutex<Option<Raw>>,
    wake: Condvar,
    cancel: CancelToken,
    glyphs: Arc<Typeface>,
}

fn locked<T>(m: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    m.lock().ok()
}

impl Shared {
    fn look(&self) -> Option<Look> {
        locked(&self.look).map(|l| *l)
    }

    fn take_raw(&self) -> Option<Raw> {
        let mut g = locked(&self.mailbox)?;
        if g.is_none() {
            g = self.wake.wait_timeout(g, GRAB_WAIT).ok()?.0;
        }
        g.take()
    }

    fn put_raw(&self, raw: Raw) {
        if let Some(mut g) = locked(&self.mailbox) {
            *g = Some(raw);
        }
        self.wake.notify_one();
    }

    fn ctx(&self, seed: u32) -> Ctx<'_> {
        Ctx {
            seed,
            glyphs: Some(self.glyphs.as_ref() as &dyn Glyphs),
        }
    }
}

pub struct Session {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    threads: Vec<JoinHandle<()>>,
}

impl Session {
    pub fn start(
        device: PathBuf,
        want: Want,
        look: Look,
        glyphs: Arc<Typeface>,
        waker: &Waker,
    ) -> Session {
        let shared = Arc::new(Shared {
            look: Mutex::new(look),
            still: Mutex::new(None),
            tiny: Mutex::new(None),
            tiles_on: AtomicBool::new(false),
            mailbox: Mutex::new(None),
            wake: Condvar::new(),
            cancel: CancelToken::new(),
            glyphs,
        });
        let (commands, rx) = mpsc::channel();
        let mut threads = Vec::new();
        let (s, w) = (shared.clone(), waker.clone());
        threads.extend(
            std::thread::Builder::new()
                .name("camera-grab".into())
                .spawn(move || capture(&s, &device, want, &w))
                .ok(),
        );
        let (s, w) = (shared.clone(), waker.clone());
        threads.extend(
            std::thread::Builder::new()
                .name("camera-work".into())
                .spawn(move || work(&s, &rx, &w))
                .ok(),
        );
        let (s, w) = (shared.clone(), waker.clone());
        threads.extend(
            std::thread::Builder::new()
                .name("camera-tiles".into())
                .spawn(move || tiles(&s, &w))
                .ok(),
        );
        Session {
            shared,
            commands,
            threads,
        }
    }

    pub fn set_look(&self, look: Look) {
        if let Some(mut l) = locked(&self.shared.look) {
            *l = look;
        }
    }

    pub fn set_tiles(&self, on: bool) {
        self.shared.tiles_on.store(on, Ordering::Relaxed);
    }

    pub fn still(&self) -> Option<Arc<Raster>> {
        locked(&self.shared.still).and_then(|s| s.clone())
    }

    pub fn glyphs(&self) -> Arc<Typeface> {
        self.shared.glyphs.clone()
    }

    pub fn record(&self, r: Recording) {
        let _ = self.commands.send(Command::Record(r));
    }

    pub fn stop_recording(&self) {
        let _ = self.commands.send(Command::Stop);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.cancel.cancel();
        self.shared.wake.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn capture(shared: &Shared, device: &Path, want: Want, waker: &Waker) {
    let mut stream = match Stream::open(device, want) {
        Ok(s) => s,
        Err(e) => {
            waker.send(Opened(Err(e)));
            return;
        }
    };
    let mode = stream.mode();
    let stride = stream.stride() as usize;
    waker.send(Opened(Ok(mode)));
    let mut buf = Vec::new();
    while !shared.cancel.is_cancelled() {
        match stream.grab(GRAB_WAIT, &mut buf) {
            Ok(true) => shared.put_raw(Raw {
                bytes: std::mem::take(&mut buf),
                mode,
                stride,
            }),
            Ok(false) => {}
            Err(e) => {
                waker.send(Lost(e.to_string()));
                return;
            }
        }
    }
}

struct Rec {
    plan: Plan,
    path: PathBuf,
    hw: usize,
    feed: Option<Feed>,
    opened: Instant,
    started: Instant,
}

fn even(v: usize) -> u32 {
    (v & !1) as u32
}

impl Rec {
    fn hw(&self) -> Hw {
        self.plan.hws.get(self.hw).copied().unwrap_or(Hw::Software)
    }

    fn open(&mut self, frame: &Raster) -> Result<()> {
        let input = Input {
            width: frame.w as u32,
            height: frame.h as u32,
            format: PixelFormat::Rgba,
            crop: Crop {
                x: 0,
                y: 0,
                w: even(frame.w),
                h: even(frame.h),
            },
        };
        let args = encode::segment_args(&self.plan, self.hw(), &input, &self.path);
        self.feed = Some(Cmd::tool("ffmpeg")?.args(args).spawn_feed()?);
        self.opened = Instant::now();
        Ok(())
    }

    fn write(&mut self, frame: &Raster) -> Result<()> {
        loop {
            if self.feed.is_none() {
                self.open(frame)?;
            }
            let Some(feed) = self.feed.as_mut() else {
                bail!("the encoder is not running");
            };
            let wrote = feed.write(&frame.px, Instant::now() + WRITE_DEADLINE);
            let trial = self.opened.elapsed() < PROBATION;
            if wrote.is_ok() && (!trial || feed.running()) {
                return Ok(());
            }
            if !trial {
                bail!("the encoder stopped");
            }
            let why = self
                .feed
                .take()
                .and_then(|f| f.finish(Duration::ZERO).ok())
                .map(|f| f.stderr_str())
                .unwrap_or_default();
            let _ = std::fs::remove_file(&self.path);
            let why = why.trim().lines().last().unwrap_or("").to_string();
            if self.hw + 1 >= self.plan.hws.len() {
                bail!("the {} encoder did not start: {why}", self.hw().name());
            }
            self.hw += 1;
        }
    }

    fn finish(mut self) -> Result<Clip> {
        let finished = self
            .feed
            .take()
            .context("the recording never started")?
            .finish(FINISH_GRACE)?;
        let size = std::fs::metadata(&self.path).map_or(0, |m| m.len());
        if size == 0 {
            let why = finished.describe_failure("ffmpeg");
            let _ = std::fs::remove_file(&self.path);
            bail!("{why}");
        }
        Ok(Clip {
            path: self.path,
            seconds: self.started.elapsed().as_secs(),
            size_bytes: size,
        })
    }
}

fn work(shared: &Shared, rx: &Receiver<Command>, waker: &Waker) {
    let mut rec: Option<Rec> = None;
    let mut seed = 0u32;
    let mut bad = 0u32;
    while !shared.cancel.is_cancelled() {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                Command::Record(r) => {
                    let now = Instant::now();
                    rec = Some(Rec {
                        plan: r.plan,
                        path: r.path,
                        hw: 0,
                        feed: None,
                        opened: now,
                        started: now,
                    });
                }
                Command::Stop => {
                    if let Some(r) = rec.take() {
                        waker.send(Recorded(r.finish().map_err(|e| format!("{e:#}"))));
                    }
                }
            }
        }
        let Some(raw) = shared.take_raw() else {
            continue;
        };
        let mut full = match decode::rgba(&raw) {
            Ok(f) => f,
            Err(e) => {
                bad += 1;
                if bad == BAD_FRAMES {
                    waker.send(Lost(e.to_string()));
                }
                continue;
            }
        };
        bad = 0;
        let Some(look) = shared.look() else { continue };
        if look.mirror {
            full.mirror();
        }
        let full = Arc::new(full);
        if shared.tiles_on.load(Ordering::Relaxed) {
            let tiny = Arc::new(full.fit(TILE_WIDTH));
            if let Some(mut t) = locked(&shared.tiny) {
                *t = Some(tiny);
            }
        }
        let preview = full.fit(PREVIEW_WIDTH);
        if let Some(mut s) = locked(&shared.still) {
            *s = Some(full);
        }
        seed = seed.wrapping_add(1);
        let shown = match look.filter {
            Some(f) => filters::render(f, look.strength, &preview, &shared.ctx(seed)),
            None => preview,
        };
        if let Some(r) = rec.as_mut()
            && let Err(e) = r.write(&shown)
        {
            if let Some(dead) = rec.take() {
                drop(dead.feed);
                let _ = std::fs::remove_file(&dead.path);
            }
            waker.send(Recorded(Err(format!("{e:#}"))));
        }
        if let Ok(img) = Image::from_rgba(shown.w as u32, shown.h as u32, shown.px) {
            waker.send_latest("camera.frame", Preview(img));
        }
    }
    if let Some(r) = rec.take() {
        let _ = r.finish();
    }
}

fn tiles(shared: &Shared, waker: &Waker) {
    let total = FILTERS.len() + 1;
    let mut next = 0usize;
    while !shared.cancel.wait_timeout(TILE_TICK) {
        if !shared.tiles_on.load(Ordering::Relaxed) {
            continue;
        }
        let Some(tiny) = locked(&shared.tiny).and_then(|t| t.clone()) else {
            continue;
        };
        let mut batch = Vec::new();
        for _ in 0..TILE_BATCH {
            let index = next % total;
            next += 1;
            let shown = match index.checked_sub(1).and_then(|i| FILTERS.get(i)) {
                Some(f) => filters::render(f, 1.0, &tiny, &shared.ctx(0)),
                None => (*tiny).clone(),
            };
            if let Ok(img) = Image::from_rgba(shown.w as u32, shown.h as u32, shown.px) {
                batch.push((index, img));
            }
        }
        waker.send_latest("camera.tiles", Tiles(batch));
    }
}

pub fn grab_still(device: &Path, want: Want, mirror: bool) -> Result<Raster> {
    let mut stream = Stream::open(device, want).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mode = stream.mode();
    let stride = stream.stride() as usize;
    let started = Instant::now();
    let mut seen = 0u32;
    let mut buf = Vec::new();
    loop {
        if started.elapsed() > SETTLE_LIMIT {
            bail!("the camera sent no picture");
        }
        if !stream
            .grab(GRAB_WAIT, &mut buf)
            .map_err(|e| anyhow::anyhow!("{e}"))?
        {
            continue;
        }
        seen += 1;
        if seen < SETTLE_FRAMES {
            continue;
        }
        let raw = Raw {
            bytes: std::mem::take(&mut buf),
            mode,
            stride,
        };
        if let Ok(mut img) = decode::rgba(&raw) {
            if mirror {
                img.mirror();
            }
            return Ok(img);
        }
    }
}
