use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use libmpv2::events::{Event, PropertyData};
use libmpv2::{Format, Mpv};
use rot_ui::Waker;

pub const PROPS_KEY: &str = "playback.props";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReplayGain {
    Off,
    #[default]
    Track,
    Album,
}

impl ReplayGain {
    pub fn mpv(self) -> &'static str {
        match self {
            ReplayGain::Off => "no",
            ReplayGain::Track => "track",
            ReplayGain::Album => "album",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gapless {
    Off,
    #[default]
    Weak,
    Always,
}

impl Gapless {
    pub fn mpv(self) -> &'static str {
        match self {
            Gapless::Off => "no",
            Gapless::Weak => "weak",
            Gapless::Always => "yes",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub volume: u32,
    pub hwdec: String,
    pub resume: bool,
    pub state_dir: PathBuf,
    pub screenshot_dir: PathBuf,
    pub mpv_config: bool,
    pub extra: BTreeMap<String, String>,
    pub replaygain: ReplayGain,
    pub preamp_db: f64,
    pub gapless: Gapless,
    pub exclusive: bool,
    pub device: String,
    pub prefetch: bool,
    pub option_prefix: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Props {
    pub pause: bool,
    pub pos: f64,
    pub duration: f64,
    pub volume: f64,
    pub mute: bool,
    pub speed: f64,
    pub title: String,
    pub path: String,
    pub artist: String,
    pub album: String,
    pub buffering: bool,
    pub idle: bool,
    pub loop_file: bool,
    pub loop_playlist: bool,
    pub ab_a: Option<f64>,
    pub ab_b: Option<f64>,
    pub chapter: i64,
    pub sub_visible: bool,
    pub aspect: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Sub,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: i64,
    pub kind: TrackKind,
    pub title: String,
    pub lang: String,
    pub codec: String,
    pub selected: bool,
    pub cover: bool,
}

impl Track {
    pub fn label(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        for p in [self.title.as_str(), self.lang.as_str()] {
            if !p.is_empty() {
                parts.push(p);
            }
        }
        if parts.is_empty() {
            format!("Track {}", self.id)
        } else {
            parts.join(" - ")
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub time: f64,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lists {
    pub tracks: Vec<Track>,
    pub playlist: Vec<Entry>,
    pub current: Option<usize>,
    pub chapters: Vec<Chapter>,
}

impl Lists {
    pub fn has_video(&self) -> bool {
        self.tracks
            .iter()
            .any(|t| t.kind == TrackKind::Video && !t.cover)
    }

    pub fn tracks_of(&self, kind: TrackKind) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(move |t| t.kind == kind)
    }
}

pub struct PropsChanged(pub Props);

pub struct ListsChanged(pub Lists);

pub struct PlayFailed {
    pub path: String,
    pub reason: String,
}

pub struct Loaded;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Add {
    Replace,
    Append,
    AppendPlay,
}

impl Add {
    fn flag(self) -> &'static str {
        match self {
            Add::Replace => "replace",
            Add::Append => "append",
            Add::AppendPlay => "append-play",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct AudioDevice {
    pub name: String,
    pub description: String,
}

pub struct Player {
    mpv: Arc<Mpv>,
    stop: Arc<AtomicBool>,
    events: Option<JoinHandle<()>>,
    ytdl: AtomicBool,
}

type Done = Result<(), String>;

fn mpv_error(e: &libmpv2::Error) -> String {
    let libmpv2::Error::Raw(code) = e else {
        return format!("{e}");
    };
    match *code {
        -13 => "the file could not be loaded".into(),
        -14 => "the audio output could not be opened".into(),
        -15 => "the video output could not be opened".into(),
        -16 => "there is nothing to play".into(),
        -17 => "unrecognized file format".into(),
        -18 => "unsupported".into(),
        -4 => "out of memory".into(),
        -7 => "invalid parameter".into(),
        -8 => "property not found".into(),
        c => format!("mpv error {c}"),
    }
}

fn done(r: libmpv2::Result<()>) -> Done {
    r.map_err(|e| mpv_error(&e))
}

impl Player {
    pub fn new(opts: &Options, waker: Waker) -> Result<(Player, Vec<String>), String> {
        let mut warnings: Vec<String> = Vec::new();
        let state = opts.state_dir.join("watch_later");
        let shots = &opts.screenshot_dir;
        let p = opts;
        let mpv = Mpv::with_initializer(|init| {
            init.set_option("vo", "libmpv".to_string())?;
            init.set_option("idle", "yes".to_string())?;
            init.set_option("osc", false)?;
            init.set_option("osd-level", 0i64)?;
            init.set_option("input-default-bindings", false)?;
            init.set_option("input-vo-keyboard", false)?;
            init.set_option("audio-display", "no".to_string())?;
            init.set_option("gapless-audio", p.gapless.mpv().to_string())?;
            init.set_option("prefetch-playlist", p.prefetch)?;
            init.set_option("replaygain", p.replaygain.mpv().to_string())?;
            init.set_option("replaygain-preamp", p.preamp_db)?;
            init.set_option("audio-exclusive", p.exclusive)?;
            if !p.device.is_empty() {
                init.set_option("audio-device", p.device.clone())?;
            }
            init.set_option("keep-open", "no".to_string())?;
            init.set_option("vid", "no".to_string())?;
            init.set_option("sub-auto", "fuzzy".to_string())?;
            init.set_option("screenshot-format", "png".to_string())?;
            init.set_option("hwdec", p.hwdec.clone())?;
            init.set_option("volume", i64::from(p.volume))?;
            init.set_option("save-position-on-quit", p.resume)?;
            init.set_option("resume-playback", p.resume)?;
            init.set_option("watch-later-dir", state.to_string_lossy().into_owned())?;
            init.set_option("screenshot-directory", shots.to_string_lossy().into_owned())?;
            if p.mpv_config {
                if let Ok(c) = rot_sys::fsutil::xdg_config_home() {
                    init.set_option("config-dir", c.join("mpv").to_string_lossy().into_owned())?;
                }
                init.set_option("config", true)?;
            }
            for (k, v) in &p.extra {
                if let Err(e) = init.set_option(k, v.clone()) {
                    warnings.push(format!("{}{k}: {}", p.option_prefix, mpv_error(&e)));
                }
            }
            Ok(())
        })
        .map_err(|e| format!("Cannot start mpv: {}", mpv_error(&e)))?;
        let client = mpv
            .create_client(Some("rot-events"))
            .map_err(|e| format!("Cannot start mpv: {}", mpv_error(&e)))?;
        let observed: [(&str, Format); 21] = [
            ("pause", Format::Flag),
            ("time-pos", Format::Double),
            ("duration", Format::Double),
            ("volume", Format::Double),
            ("mute", Format::Flag),
            ("speed", Format::Double),
            ("media-title", Format::String),
            ("path", Format::String),
            ("metadata/by-key/artist", Format::String),
            ("metadata/by-key/album", Format::String),
            ("paused-for-cache", Format::Flag),
            ("idle-active", Format::Flag),
            ("loop-file", Format::String),
            ("loop-playlist", Format::String),
            ("ab-loop-a", Format::String),
            ("ab-loop-b", Format::String),
            ("chapter", Format::Int64),
            ("sub-visibility", Format::Flag),
            ("video-aspect-override", Format::String),
            ("track-list/count", Format::Int64),
            ("playlist/count", Format::Int64),
        ];
        for (i, (name, format)) in observed.iter().enumerate() {
            client
                .observe_property(name, *format, i as u64)
                .map_err(|e| format!("Cannot observe {name}: {}", mpv_error(&e)))?;
        }
        for (i, name) in ["playlist-pos", "chapter-list/count"].iter().enumerate() {
            client
                .observe_property(name, Format::Int64, (observed.len() + i) as u64)
                .map_err(|e| format!("Cannot observe {name}: {}", mpv_error(&e)))?;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let events = {
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("mpv-events".into())
                .spawn(move || event_loop(&client, &stop, &waker))
                .map_err(|e| format!("Cannot start the mpv event thread: {e}"))?
        };
        Ok((
            Player {
                mpv: Arc::new(mpv),
                stop,
                events: Some(events),
                ytdl: AtomicBool::new(false),
            },
            warnings,
        ))
    }

    pub fn handle(&self) -> Arc<Mpv> {
        self.mpv.clone()
    }

    fn cmd(&self, name: &str, args: &[&str]) -> Done {
        done(self.mpv.command(name, args))
    }

    fn set<T: libmpv2::SetData>(&self, name: &str, v: T) -> Done {
        done(self.mpv.set_property(name, v))
    }

    pub fn set_video(&self, on: bool) -> Done {
        self.set("vid", if on { "auto" } else { "no" }.to_string())
    }

    fn enable_ytdl_for(&self, target: &str) {
        let remote = target.contains("://") && !target.starts_with("file://");
        if remote && !self.ytdl.swap(true, Ordering::Relaxed) {
            let _ = self.set("ytdl", true);
        }
    }

    pub fn load(&self, target: &str, how: Add) -> Done {
        self.enable_ytdl_for(target);
        self.cmd("loadfile", &[target, how.flag()])
    }

    pub fn load_with(&self, target: &str, how: Add, options: &[(&str, String)]) -> Done {
        let joined = options
            .iter()
            .map(|(k, v)| format!("{k}=%{}%{v}", v.len()))
            .collect::<Vec<_>>()
            .join(",");
        self.cmd("loadfile", &[target, how.flag(), "-1", &joined])
    }

    pub fn insert_at(&self, target: &str, index: usize, options: &[(&str, String)]) -> Done {
        let joined = options
            .iter()
            .map(|(k, v)| format!("{k}=%{}%{v}", v.len()))
            .collect::<Vec<_>>()
            .join(",");
        self.cmd(
            "loadfile",
            &[target, "insert-at", &index.to_string(), &joined],
        )
    }

    pub fn set_replaygain(&self, mode: ReplayGain) -> Done {
        self.set("replaygain", mode.mpv().to_string())
    }

    pub fn load_playlist(&self, target: &str, how: Add) -> Done {
        self.enable_ytdl_for(target);
        self.cmd("loadlist", &[target, how.flag()])
    }

    pub fn play_index(&self, i: usize) -> Done {
        self.set("playlist-pos", i as i64)?;
        self.set("pause", false)
    }

    pub fn remove(&self, i: usize) -> Done {
        self.cmd("playlist-remove", &[&i.to_string()])
    }

    pub fn move_entry(&self, from: usize, to: usize) -> Done {
        self.cmd("playlist-move", &[&from.to_string(), &to.to_string()])
    }

    pub fn clear(&self) -> Done {
        self.cmd("playlist-clear", &[])?;
        self.cmd("stop", &[])
    }

    pub fn shuffle(&self, on: bool) -> Done {
        self.cmd(
            if on {
                "playlist-shuffle"
            } else {
                "playlist-unshuffle"
            },
            &[],
        )
    }

    pub fn stop(&self) -> Done {
        self.cmd("stop", &[])
    }

    pub fn set_pause(&self, on: bool) -> Done {
        self.set("pause", on)
    }

    pub fn next(&self) -> Done {
        self.cmd("playlist-next", &[])
    }

    pub fn previous(&self) -> Done {
        self.cmd("playlist-prev", &[])
    }

    pub fn seek_to(&self, secs: f64, exact: bool) -> Done {
        let flags = if exact {
            "absolute+exact"
        } else {
            "absolute+keyframes"
        };
        self.cmd("seek", &[&format!("{secs:.3}"), flags])
    }

    pub fn seek_by(&self, secs: f64) -> Done {
        self.cmd("seek", &[&format!("{secs:.3}"), "relative+exact"])
    }

    pub fn frame_step(&self, forward: bool) -> Done {
        self.cmd(
            if forward {
                "frame-step"
            } else {
                "frame-back-step"
            },
            &[],
        )
    }

    pub fn set_volume(&self, v: f64) -> Done {
        self.set("volume", v.clamp(0.0, 150.0))
    }

    pub fn set_mute(&self, on: bool) -> Done {
        self.set("mute", on)
    }

    pub fn set_speed(&self, v: f64) -> Done {
        self.set("speed", v.clamp(0.25, 4.0))
    }

    pub fn set_aid(&self, id: Option<i64>) -> Done {
        self.set("aid", id.map_or("no".to_string(), |i| i.to_string()))
    }

    pub fn set_sid(&self, id: Option<i64>) -> Done {
        self.set("sid", id.map_or("no".to_string(), |i| i.to_string()))
    }

    pub fn set_chapter(&self, i: usize) -> Done {
        self.set("chapter", i as i64)
    }

    pub fn add_subtitle(&self, path: &Path) -> Done {
        self.cmd("sub-add", &[&path.to_string_lossy(), "select"])
    }

    pub fn set_sub_visible(&self, on: bool) -> Done {
        self.set("sub-visibility", on)
    }

    pub fn nudge(&self, property: &str, by: f64) -> Done {
        self.cmd("add", &[property, &format!("{by}")])
    }

    pub fn ab_loop(&self) -> Done {
        self.cmd("ab-loop", &[])
    }

    pub fn set_loop_file(&self, on: bool) -> Done {
        self.set("loop-file", if on { "inf" } else { "no" }.to_string())
    }

    pub fn set_loop_playlist(&self, on: bool) -> Done {
        self.set("loop-playlist", if on { "inf" } else { "no" }.to_string())
    }

    pub fn set_i64(&self, name: &str, v: i64) -> Done {
        self.set(name, v)
    }

    pub fn cycle(&self, property: &str) -> Done {
        self.cmd("cycle", &[property])
    }

    pub fn cycle_values(&self, property: &str, values: &[&str]) -> Done {
        let mut args = vec![property];
        args.extend_from_slice(values);
        self.cmd("cycle-values", &args)
    }

    pub fn set_option_text(&self, name: &str, value: &str) -> Done {
        self.set(name, value.to_string())
    }

    pub fn screenshot(&self, with_subs: bool) -> Done {
        self.cmd(
            "screenshot",
            &[if with_subs { "subtitles" } else { "video" }],
        )
    }

    pub fn audio_devices(&self) -> Vec<AudioDevice> {
        self.mpv
            .get_property::<String>("audio-device-list")
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    pub fn property_f64(&self, name: &str) -> Option<f64> {
        self.mpv.get_property::<f64>(name).ok()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.mpv.command("quit", &[]);
        if let Some(h) = self.events.take() {
            let _ = h.join();
        }
    }
}

struct Reader<'a>(&'a Mpv);

impl Reader<'_> {
    fn text(&self, name: &str) -> String {
        self.0.get_property::<String>(name).unwrap_or_default()
    }

    fn int(&self, name: &str) -> Option<i64> {
        self.0.get_property::<i64>(name).ok()
    }

    fn flag(&self, name: &str) -> bool {
        self.0.get_property::<bool>(name).unwrap_or(false)
    }

    fn real(&self, name: &str) -> f64 {
        self.0.get_property::<f64>(name).unwrap_or(0.0)
    }

    fn lists(&self) -> Lists {
        let count = |name: &str| usize::try_from(self.int(name).unwrap_or(0)).unwrap_or(0);
        let tracks = (0..count("track-list/count"))
            .filter_map(|i| {
                let p = |k: &str| format!("track-list/{i}/{k}");
                let kind = match self.text(&p("type")).as_str() {
                    "video" => TrackKind::Video,
                    "audio" => TrackKind::Audio,
                    "sub" => TrackKind::Sub,
                    _ => return None,
                };
                Some(Track {
                    id: self.int(&p("id"))?,
                    kind,
                    title: self.text(&p("title")),
                    lang: self.text(&p("lang")),
                    codec: self.text(&p("codec")),
                    selected: self.flag(&p("selected")),
                    cover: self.flag(&p("albumart")),
                })
            })
            .collect();
        let mut current = None;
        let playlist = (0..count("playlist/count"))
            .map(|i| {
                if self.flag(&format!("playlist/{i}/current")) {
                    current = Some(i);
                }
                Entry {
                    path: self.text(&format!("playlist/{i}/filename")),
                    title: self.text(&format!("playlist/{i}/title")),
                }
            })
            .collect();
        let chapters = (0..count("chapter-list/count"))
            .map(|i| Chapter {
                time: self.real(&format!("chapter-list/{i}/time")),
                title: self.text(&format!("chapter-list/{i}/title")),
            })
            .collect();
        Lists {
            tracks,
            playlist,
            current,
            chapters,
        }
    }
}

fn loop_set(v: &str) -> bool {
    !matches!(v, "" | "no" | "0")
}

fn mark(v: &str) -> Option<f64> {
    v.parse().ok()
}

fn apply(p: &mut Props, name: &str, change: &PropertyData<'_>) {
    let text = || match change {
        PropertyData::Str(s) | PropertyData::OsdStr(s) => (*s).to_string(),
        _ => String::new(),
    };
    let flag = |default: bool| match change {
        PropertyData::Flag(b) => *b,
        _ => default,
    };
    let real = |default: f64| match change {
        PropertyData::Double(d) => *d,
        PropertyData::Int64(i) => *i as f64,
        _ => default,
    };
    match name {
        "pause" => p.pause = flag(false),
        "time-pos" => p.pos = real(0.0),
        "duration" => p.duration = real(0.0),
        "volume" => p.volume = real(0.0),
        "mute" => p.mute = flag(false),
        "speed" => p.speed = real(1.0),
        "media-title" => p.title = text(),
        "path" => p.path = text(),
        "metadata/by-key/artist" => p.artist = text(),
        "metadata/by-key/album" => p.album = text(),
        "paused-for-cache" => p.buffering = flag(false),
        "idle-active" => p.idle = flag(true),
        "loop-file" => p.loop_file = loop_set(&text()),
        "loop-playlist" => p.loop_playlist = loop_set(&text()),
        "ab-loop-a" => p.ab_a = mark(&text()),
        "ab-loop-b" => p.ab_b = mark(&text()),
        "chapter" => p.chapter = real(0.0) as i64,
        "sub-visibility" => p.sub_visible = flag(true),
        "video-aspect-override" => p.aspect = text(),
        _ => {}
    }
}

const LIST_PROPS: [&str; 4] = [
    "track-list/count",
    "playlist/count",
    "playlist-pos",
    "chapter-list/count",
];

fn event_loop(mpv: &Mpv, stop: &AtomicBool, waker: &Waker) {
    let mut props = Props {
        speed: 1.0,
        idle: true,
        sub_visible: true,
        ..Props::default()
    };
    let mut sent = props.clone();
    let mut lists = Lists::default();
    let reader = Reader(mpv);
    loop {
        let mut dirty = false;
        let mut loaded = false;
        let mut failed: Option<String> = None;
        let mut first = mpv.wait_event(0.25);
        while let Some(ev) = first.take().or_else(|| mpv.wait_event(0.0)) {
            match ev {
                Ok(Event::Shutdown) => return,
                Ok(Event::PropertyChange { name, change, .. }) => {
                    if LIST_PROPS.contains(&name) {
                        dirty = true;
                    }
                    apply(&mut props, name, &change);
                }
                Ok(Event::FileLoaded) => {
                    loaded = true;
                    dirty = true;
                }
                Ok(Event::VideoReconfig) => dirty = true,
                Ok(_) => {}
                Err(e) => failed = Some(mpv_error(&e)),
            }
        }
        if let Some(reason) = failed {
            waker.send(PlayFailed {
                path: props.path.clone(),
                reason,
            });
            dirty = true;
        }
        if loaded {
            waker.send(Loaded);
        }
        if dirty {
            let fresh = reader.lists();
            if fresh != lists {
                lists = fresh;
                waker.send(ListsChanged(lists.clone()));
            }
        }
        if props != sent {
            sent = props.clone();
            waker.send_latest(PROPS_KEY, PropsChanged(props.clone()));
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
    }
}
