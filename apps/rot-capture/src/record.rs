use smithay_client_toolkit as sctk;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Feed};
use serde::Serialize;

use crate::config::Recording;
use crate::desk::{self, Rect};
use crate::grab::{Grabber, Next, Raw, Source, upright};
use crate::overlay::{Mode, Picked, Purpose};
use crate::shot::{config, grab_all, select};
use crate::{RecordOpts, countdown, flag, tray};
use rot_capture::deliver::{self, Saved};
use rot_capture::encode::{self, Clip, Crop, Hw, Input, PixelFormat, Plan, Volume};
use rot_capture::media::{Container, Encoder, VideoCodec};

const PROBATION: Duration = Duration::from_secs(3);
const FINISH_GRACE: Duration = Duration::from_secs(5);
const WRITE_DEADLINE: Duration = Duration::from_secs(2);
const SEGMENT_EXT: &str = "mkv";
const POLL: Duration = Duration::from_millis(100);
const DEFAULT_FPS: u32 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Stop,
    Pause,
    Resume,
    PauseOrResume,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ev {
    Control(Control),
    Captured(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Area {
    Whole,
    Part { rel: Rect, logical_width: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub source: Source,
    pub area: Area,
    pub screen: Option<String>,
}

#[derive(Serialize)]
struct Report {
    path: PathBuf,
    seconds: f64,
    container: Container,
    video_codec: Option<VideoCodec>,
    encoder: &'static str,
    width: u32,
    height: u32,
    size_bytes: u64,
}

fn volume(percent: u32) -> Volume {
    Volume(f64::from(percent.min(400)) / 100.0)
}

fn plan(o: &RecordOpts, r: &Recording) -> Result<Plan> {
    let container = o.container.unwrap_or(r.container);
    let video = o.video_codec.unwrap_or(r.video_codec);
    let encoder: Encoder = o.encoder.unwrap_or(r.encoder);
    let fps = match o.fps.unwrap_or(r.frame_rate) {
        0 => DEFAULT_FPS,
        n => n.min(120),
    };
    let clip = container.animated().then(|| Clip {
        width: r.clip_width.max(2),
        length: Duration::from_secs(u64::from(r.clip_length.max(1))),
    });
    let fps = if clip.is_some() {
        fps.min(r.clip_frame_rate.max(1))
    } else {
        fps
    };
    let plan = Plan {
        clip,
        container,
        video,
        audio: o.audio_codec.unwrap_or(r.audio_codec),
        quality: o.quality.unwrap_or(r.quality),
        fps,
        hws: encode::candidates(encoder, container, video)?,
        system: flag(o.system_audio, o.no_system_audio, r.system_audio)
            .then(|| volume(r.system_volume)),
        microphone: flag(o.microphone, o.no_microphone, r.microphone)
            .then(|| volume(r.microphone_volume)),
    };
    plan.check()?;
    Ok(plan)
}

fn part_of(head: &desk::Head, r: Rect) -> Target {
    let cut = r.intersect(&head.area);
    Target {
        source: Source::Screen(head.name.clone()),
        area: Area::Part {
            rel: Rect::new(cut.x - head.area.x, cut.y - head.area.y, cut.w, cut.h),
            logical_width: head.area.w,
        },
        screen: Some(head.name.clone()),
    }
}

fn whole(name: &str) -> Target {
    Target {
        source: Source::Screen(name.to_string()),
        area: Area::Whole,
        screen: Some(name.to_string()),
    }
}

fn head_for(layout: &desk::Layout, r: Rect) -> Option<&desk::Head> {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    layout
        .heads
        .iter()
        .find(|h| h.area.contains(cx, cy))
        .or_else(|| {
            layout
                .heads
                .iter()
                .find(|h| !h.area.intersect(&r).is_empty())
        })
}

fn window_target(layout: &desk::Layout, w: &desk::Win) -> Result<Target> {
    let screen = head_for(layout, w.area).map(|h| h.name.clone());
    match &w.identifier {
        Some(id) => Ok(Target {
            source: Source::Window(id.clone()),
            area: Area::Whole,
            screen,
        }),
        None => head_for(layout, w.area)
            .map(|h| part_of(h, w.area))
            .context("the window is not on any screen"),
    }
}

fn choose(o: &RecordOpts) -> Result<Option<Target>> {
    let t = &o.target;
    if t.all {
        bail!(rot_core::cli::Usage(
            "a recording shows one screen, one window or one area; --all is for screenshots".into()
        ));
    }
    if let Some(name) = &t.screen {
        return Ok(Some(whole(name)));
    }
    let layout = desk::layout()?;
    if let Some(r) = t.region {
        let head = head_for(&layout, r).context("the area is not on any screen")?;
        return Ok(Some(part_of(head, r)));
    }
    if let Some(id) = t.window {
        let w = layout.window(id).context("there is no such window")?;
        return window_target(&layout, w).map(Some);
    }
    let g = grab_all(false)?;
    let Some(outcome) = select(
        &g.screens,
        &g.layout.windows,
        Purpose::Record,
        Mode::Region,
        false,
    )?
    else {
        return Ok(None);
    };
    drop(g);
    match outcome.picked {
        Picked::Screen(name) => Ok(Some(whole(&name))),
        Picked::Window(w) => window_target(&layout, &w).map(Some),
        Picked::Area(r) => {
            let head = head_for(&layout, r).context("the area is not on any screen")?;
            Ok(Some(part_of(head, r)))
        }
        Picked::Color(_) => Ok(None),
    }
}

pub fn run(o: &RecordOpts) -> Result<()> {
    if tray::busy() {
        return tray::call(Control::Stop);
    }
    let cfg = config().value.recording;
    let plan = plan(o, &cfg)?;
    let cursor = flag(o.cursor, o.no_cursor, cfg.cursor);
    let Some(target) = choose(o)? else {
        return Ok(());
    };
    let (out, reserved) = match &o.output {
        Some(p) => (std::path::absolute(p).unwrap_or_else(|_| p.clone()), false),
        None => (
            deliver::reserve(
                &cfg.dir(),
                &deliver::stamp(&cfg.filename, deliver::CAPTURE),
                plan.container.ext(),
            )?,
            true,
        ),
    };
    let release = |out: &Path| {
        if reserved && std::fs::metadata(out).is_ok_and(|m| m.len() == 0) {
            let _ = std::fs::remove_file(out);
        }
    };
    let count = o.countdown.unwrap_or(cfg.countdown);
    let go = count == 0
        || countdown::run(count, target.screen.clone()).inspect_err(|_| release(&out))?;
    if !go {
        release(&out);
        return Ok(());
    }
    let done = record(plan.clone(), target, cursor, &out).inspect_err(|_| release(&out))?;
    let size_bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    let report = Report {
        path: out.clone(),
        seconds: done.seconds,
        container: plan.container,
        video_codec: (!plan.container.animated()).then_some(plan.video),
        encoder: done.hw.name(),
        width: done.input.crop.w,
        height: done.input.crop.h,
        size_bytes,
    };
    rot_core::cli::emit(o.json, &report, |r| println!("{}", r.path.display()))?;
    if let Some(why) = &done.stopped_by {
        rot_desktop::notify::problem("Capture", "The recording stopped", why);
    }
    if !o.json {
        deliver::toast(&Saved {
            brand: deliver::CAPTURE,
            path: Some(out),
            what: "Recording",
            detail: format!(
                "{} × {}, {}, {}",
                report.width,
                report.height,
                rot_core::fmt::clock(report.seconds),
                rot_core::fmt::bytes(size_bytes)
            ),
            picture: false,
            copied: false,
        });
    }
    Ok(())
}

pub fn control(c: Control) -> Result<()> {
    if !tray::busy() {
        bail!("no recording is running");
    }
    tray::call(c)
}

struct Done {
    seconds: f64,
    hw: Hw,
    input: Input,
    stopped_by: Option<String>,
}

struct Frame {
    data: Vec<u8>,
    width: u32,
    height: u32,
    format: PixelFormat,
    serial: u64,
}

type Slot = Arc<Mutex<Option<Frame>>>;

fn store(slot: &Slot, raw: Raw<'_>, serial: u64) {
    let normal = matches!(
        raw.transform,
        sctk::reexports::client::protocol::wl_output::Transform::Normal
    );
    let (data, width, height, format) = if normal {
        let row = raw.width as usize * 4;
        let mut data = Vec::with_capacity(row * raw.height as usize);
        for line in raw.bgrx.chunks(raw.stride).take(raw.height as usize) {
            if let Some(px) = line.get(..row) {
                data.extend_from_slice(px);
            }
        }
        (data, raw.width, raw.height, PixelFormat::Bgr0)
    } else {
        match upright(raw) {
            Some(p) => (p.rgba, p.width, p.height, PixelFormat::Rgba),
            None => return,
        }
    };
    if let Ok(mut s) = slot.lock() {
        *s = Some(Frame {
            data,
            width,
            height,
            format,
            serial,
        });
    }
}

fn capture(
    target: Source,
    cursor: bool,
    slot: Slot,
    stop: CancelToken,
    events: async_channel::Sender<Ev>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let stream = Grabber::connect(matches!(target, Source::Window(_)))
            .and_then(|g| g.stream(target, cursor));
        let mut stream = match stream {
            Ok(s) => s,
            Err(e) => {
                let _ = events.send_blocking(Ev::Captured(e.to_string()));
                return;
            }
        };
        let mut serial = 0u64;
        while !stop.is_cancelled() {
            let next = stream.next(POLL, |raw| {
                serial += 1;
                store(&slot, raw, serial);
            });
            if let Next::Ended(why) = next {
                if !stop.is_cancelled() {
                    let _ = events.send_blocking(Ev::Captured(why));
                }
                return;
            }
        }
    })
}

enum Cmd2 {
    Pause,
    Resume,
    Stop,
}

struct Live {
    feed: Feed,
    path: PathBuf,
    since: Instant,
}

struct Writer {
    plan: Plan,
    area: Area,
    hw: usize,
    stem: PathBuf,
    parts: Vec<PathBuf>,
    live: Option<Live>,
    frame: Option<Frame>,
    seen: u64,
    input: Option<Input>,
    active: Duration,
}

fn fit(f: &Frame, canvas: &Input) -> Frame {
    let (cw, ch) = (canvas.width as usize, canvas.height as usize);
    let (fw, fh) = (f.width as usize, f.height as usize);
    let mut data = vec![0u8; cw * ch * 4];
    if fw > 0 && fh > 0 {
        let scale = (cw as f64 / fw as f64).min(ch as f64 / fh as f64);
        let w = ((fw as f64 * scale) as usize).clamp(1, cw);
        let h = ((fh as f64 * scale) as usize).clamp(1, ch);
        let (ox, oy) = ((cw - w) / 2, (ch - h) / 2);
        let swap = f.format != canvas.format;
        for y in 0..h {
            let sy = (y * fh / h).min(fh - 1);
            for x in 0..w {
                let sx = (x * fw / w).min(fw - 1);
                let at = (sy * fw + sx) * 4;
                let to = ((oy + y) * cw + ox + x) * 4;
                if let (Some(src), Some(dst)) = (f.data.get(at..at + 4), data.get_mut(to..to + 4)) {
                    dst.copy_from_slice(src);
                    if swap {
                        dst.swap(0, 2);
                    }
                }
            }
        }
    }
    Frame {
        data,
        width: canvas.width,
        height: canvas.height,
        format: canvas.format,
        serial: f.serial,
    }
}

fn even(v: u32) -> u32 {
    v - v % 2
}

impl Writer {
    fn hw(&self) -> Hw {
        self.plan.hws.get(self.hw).copied().unwrap_or(Hw::Software)
    }

    fn input_for(&self, f: &Frame) -> Result<Input> {
        let crop = match &self.area {
            Area::Whole => Crop {
                x: 0,
                y: 0,
                w: even(f.width),
                h: even(f.height),
            },
            Area::Part { rel, logical_width } => {
                let scale = if *logical_width > 0.0 {
                    f64::from(f.width) / logical_width
                } else {
                    1.0
                };
                let clamp = |v: i32, max: u32| u32::try_from(v.max(0)).unwrap_or(0).min(max);
                let x = clamp(rot_base::px(rel.x, scale), f.width);
                let y = clamp(rot_base::px(rel.y, scale), f.height);
                let r = clamp(rot_base::px(rel.right(), scale), f.width);
                let b = clamp(rot_base::px(rel.bottom(), scale), f.height);
                Crop {
                    x,
                    y,
                    w: even(r.saturating_sub(x)),
                    h: even(b.saturating_sub(y)),
                }
            }
        };
        if crop.w < 2 || crop.h < 2 {
            bail!("the area is too small to record");
        }
        Ok(Input {
            width: f.width,
            height: f.height,
            format: f.format,
            crop,
        })
    }

    fn take(&mut self, slot: &Slot) -> Result<bool> {
        let Ok(mut s) = slot.lock() else {
            bail!("the capture thread failed");
        };
        if let Some(f) = s.as_ref()
            && f.serial != self.seen
        {
            self.seen = f.serial;
            self.frame = s.take();
        }
        drop(s);
        let Some(f) = &self.frame else {
            return Ok(false);
        };
        match self.input {
            Some(i) if (i.width, i.height, i.format) != (f.width, f.height, f.format) => {
                let fitted = fit(f, &i);
                self.frame = Some(fitted);
            }
            Some(_) => {}
            None => self.input = Some(self.input_for(f)?),
        }
        Ok(true)
    }

    fn open(&mut self) -> Result<()> {
        let input = self.input.context("no picture has arrived yet")?;
        let path = PathBuf::from(format!(
            "{}.part{}.{}",
            self.stem.display(),
            self.parts.len(),
            SEGMENT_EXT
        ));
        let args = encode::segment_args(&self.plan, self.hw(), &input, &path);
        let feed = Cmd::tool("ffmpeg")?.args(args).spawn_feed()?;
        self.live = Some(Live {
            feed,
            path,
            since: Instant::now(),
        });
        Ok(())
    }

    fn write(&mut self) -> Result<()> {
        loop {
            if self.live.is_none() {
                self.open()?;
            }
            let (Some(live), Some(f)) = (self.live.as_mut(), self.frame.as_ref()) else {
                return Ok(());
            };
            let wrote = live.feed.write(&f.data, Instant::now() + WRITE_DEADLINE);
            let trial = live.since.elapsed() < PROBATION;
            let alive = !trial || live.feed.running();
            if wrote.is_ok() && alive {
                return Ok(());
            }
            if !trial {
                let why = match &wrote {
                    Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                        "the encoder stopped taking pictures".to_string()
                    }
                    Err(e) => format!("the encoder stopped: {e}"),
                    Ok(()) => "the encoder stopped".to_string(),
                };
                if let Some(more) = self.close() {
                    bail!("{why}; {more}");
                }
                bail!("{why}");
            }
            let Some(dead) = self.live.take() else {
                return Ok(());
            };
            let why = dead
                .feed
                .finish(Duration::ZERO)
                .map(|f| f.stderr_str())
                .unwrap_or_default();
            let _ = std::fs::remove_file(&dead.path);
            let why = why.trim().lines().last().unwrap_or("").to_string();
            if self.hw + 1 >= self.plan.hws.len() {
                bail!(
                    "the {} encoder did not start{}",
                    self.hw().name(),
                    if why.is_empty() {
                        String::new()
                    } else {
                        format!(": {why}")
                    }
                );
            }
            eprintln!(
                "rot-capture: the {} encoder is not available ({why}); trying the next one",
                self.hw().name()
            );
            self.hw += 1;
        }
    }

    fn full(&self) -> bool {
        let recorded = self.active
            + self
                .live
                .as_ref()
                .map_or(Duration::ZERO, |l| l.since.elapsed());
        self.plan
            .clip
            .as_ref()
            .is_some_and(|c| recorded >= c.length)
    }

    fn close(&mut self) -> Option<String> {
        let live = self.live.take()?;
        self.active += live.since.elapsed();
        let finished = live.feed.finish(FINISH_GRACE);
        let size = std::fs::metadata(&live.path).map(|m| m.len()).unwrap_or(0);
        if size > 0 {
            self.parts.push(live.path);
            return None;
        }
        let _ = std::fs::remove_file(&live.path);
        Some(match finished {
            Ok(f) => f.describe_failure("ffmpeg"),
            Err(e) => format!("{e:#}"),
        })
    }

    fn run(
        mut self,
        rx: &mpsc::Receiver<Cmd2>,
        slot: &Slot,
        events: &async_channel::Sender<Ev>,
    ) -> Writer {
        let tick = Duration::from_secs(1) / self.plan.fps.max(1);
        let mut next = Instant::now();
        let mut paused = false;
        loop {
            let wait = next.saturating_duration_since(Instant::now());
            match rx.recv_timeout(wait) {
                Ok(Cmd2::Pause) => {
                    paused = true;
                    if let Some(why) = self.close() {
                        let _ = events.send_blocking(Ev::Failed(why));
                        return self;
                    }
                }
                Ok(Cmd2::Resume) => {
                    paused = false;
                    next = Instant::now();
                }
                Ok(Cmd2::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    next += tick;
                    if next < now {
                        next = now + tick;
                    }
                    if paused {
                        continue;
                    }
                    let step = self
                        .take(slot)
                        .and_then(|ready| if ready { self.write() } else { Ok(()) });
                    if let Err(e) = step {
                        let _ = events.send_blocking(Ev::Failed(format!("{e:#}")));
                        break;
                    }
                    if self.full() {
                        let _ = events.send_blocking(Ev::Control(Control::Stop));
                        break;
                    }
                }
            }
        }
        if let Some(why) = self.close() {
            let _ = events.send_blocking(Ev::Failed(why));
        }
        self
    }
}

fn part_stem(out: &Path) -> PathBuf {
    out.with_extension("")
}

fn kept(parts: &[PathBuf]) -> String {
    let names: Vec<String> = parts.iter().map(|p| p.display().to_string()).collect();
    format!("what was recorded is kept in {}", names.join(", "))
}

fn join(plan: &Plan, parts: &[PathBuf], out: &Path) -> Result<()> {
    let result = match parts {
        [only] if plan.container == Container::Mkv => std::fs::rename(only, out)
            .with_context(|| format!("cannot move the recording to {}", out.display())),
        _ => Cmd::tool("ffmpeg").and_then(|c| {
            c.args(encode::join_args(plan, out))
                .stdin_bytes(encode::concat_list(parts))
                .unbounded()
                .run_checked(&CancelToken::new(), "ffmpeg")
                .map(|_| ())
        }),
    };
    match result {
        Ok(()) => {
            for p in parts {
                let _ = std::fs::remove_file(p);
            }
            Ok(())
        }
        Err(e) => Err(e.context(kept(parts))),
    }
}

fn record(plan: Plan, target: Target, cursor: bool, out: &Path) -> Result<Done> {
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let (ev_tx, ev_rx) = async_channel::unbounded::<Ev>();
    let signals = CancelToken::new();
    signals.install_signal_handler()?;
    let sig_tx = ev_tx.clone();
    std::thread::spawn(move || {
        while !sig_tx.is_closed() {
            if signals.wait_timeout(Duration::from_secs(1)) {
                let _ = sig_tx.send_blocking(Ev::Control(Control::Stop));
                return;
            }
        }
    });
    let slot: Slot = Arc::new(Mutex::new(None));
    let stop = CancelToken::new();
    let grabber = capture(
        target.source.clone(),
        cursor,
        slot.clone(),
        stop.clone(),
        ev_tx.clone(),
    );
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd2>();
    let writer = Writer {
        plan: plan.clone(),
        area: target.area.clone(),
        hw: 0,
        stem: part_stem(out),
        parts: Vec::new(),
        live: None,
        frame: None,
        seen: 0,
        input: None,
        active: Duration::ZERO,
    };
    let wtx = ev_tx.clone();
    let wslot = slot.clone();
    let writing = std::thread::spawn(move || writer.run(&cmd_rx, &wslot, &wtx));
    let stopped_by = tray::serve(ev_tx, ev_rx, |c| {
        let cmd = match c {
            Control::Pause => Cmd2::Pause,
            Control::Resume | Control::PauseOrResume => Cmd2::Resume,
            Control::Stop => Cmd2::Stop,
        };
        let _ = cmd_tx.send(cmd);
    });
    stop.cancel();
    let _ = cmd_tx.send(Cmd2::Stop);
    let w = writing
        .join()
        .map_err(|_| anyhow!("the recording thread failed"))?;
    let _ = grabber.join();
    let stopped_by = stopped_by?;
    let nothing = match &stopped_by {
        Some(why) => format!("nothing was recorded: {why}"),
        None => "nothing was recorded".to_string(),
    };
    let input = w.input.context(nothing.clone())?;
    if w.parts.is_empty() {
        bail!(nothing);
    }
    join(&plan, &w.parts, out)?;
    Ok(Done {
        seconds: w.active.as_secs_f64(),
        hw: w.hw(),
        input,
        stopped_by,
    })
}
