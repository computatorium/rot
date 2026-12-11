use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use futures_lite::StreamExt;
use futures_lite::io::{AsyncBufReadExt, BufReader};
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, run_tool};
use serde_json::Value;

use crate::backend::{Backoff, Reporter};

pub const DEFAULT_SINK: &str = "@DEFAULT_AUDIO_SINK@";
pub const DEFAULT_SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vol {
    pub percent: u16,
    pub muted: bool,
}

pub fn parse_wpctl(out: &str) -> Option<Vol> {
    let rest = out.trim().strip_prefix("Volume:")?.trim();
    let mut it = rest.split_whitespace();
    let v: f64 = it.next()?.parse().ok()?;
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    Some(Vol {
        percent: rot_base::px(v * 100.0, 1.0).clamp(0, 1000) as u16,
        muted: it.any(|w| w == "[MUTED]"),
    })
}

pub fn get_volume(target: &str) -> Option<Vol> {
    let out = Cmd::tool("wpctl")
        .ok()?
        .args(["get-volume", target])
        .capture(&CancelToken::new())
        .ok()?;
    out.success().then(|| parse_wpctl(&out.stdout_str()))?
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Device {
    pub id: u32,
    pub name: String,
    pub label: String,

    pub percent: u16,
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Stream {
    pub id: u32,
    pub app: String,
    pub title: String,
    pub capture: bool,
    pub percent: u16,
    pub muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct AudioState {
    pub sinks: Vec<Device>,
    pub sources: Vec<Device>,
    pub streams: Vec<Stream>,
    pub default_sink: Option<u32>,
    pub default_source: Option<u32>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Dump {
    pub sinks: Vec<(u32, String, String)>,
    pub sources: Vec<(u32, String, String)>,

    pub streams: Vec<(u32, String, String, bool)>,
    pub default_sink: Option<String>,
    pub default_source: Option<String>,
}

fn prop<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    node.pointer("/info/props")?
        .get(key)?
        .as_str()
        .filter(|s| !s.is_empty())
}

fn default_name(entries: &[Value], key: &str) -> Option<String> {
    let value = entries
        .iter()
        .find(|e| e.get("key").and_then(Value::as_str) == Some(key))?
        .get("value")?;

    match value {
        Value::Object(o) => o.get("name")?.as_str().map(str::to_string),
        Value::String(s) => serde_json::from_str::<Value>(s)
            .ok()?
            .get("name")?
            .as_str()
            .map(str::to_string),
        _ => None,
    }
}

pub fn parse_dump(json: &str) -> Result<Dump, String> {
    let all: Vec<Value> =
        serde_json::from_str(json).map_err(|e| format!("pw-dump: unreadable output: {e}"))?;
    let mut d = Dump::default();
    for o in &all {
        let ty = o.get("type").and_then(Value::as_str).unwrap_or("");
        if ty.ends_with("Interface:Metadata") {
            if o.pointer("/props/metadata.name").and_then(Value::as_str) != Some("default") {
                continue;
            }
            let entries: &[Value] = o
                .get("metadata")
                .and_then(Value::as_array)
                .map_or(&[], Vec::as_slice);
            d.default_sink = default_name(entries, "default.audio.sink")
                .or_else(|| default_name(entries, "default.configured.audio.sink"));
            d.default_source = default_name(entries, "default.audio.source")
                .or_else(|| default_name(entries, "default.configured.audio.source"));
            continue;
        }
        if !ty.ends_with("Interface:Node") {
            continue;
        }
        let (Some(id), Some(class)) = (
            o.get("id")
                .and_then(Value::as_u64)
                .and_then(|i| u32::try_from(i).ok()),
            prop(o, "media.class"),
        ) else {
            continue;
        };
        let name = prop(o, "node.name").unwrap_or("").to_string();
        let label = prop(o, "node.description")
            .or_else(|| prop(o, "node.nick"))
            .unwrap_or(&name)
            .to_string();
        match class {
            "Audio/Sink" => d.sinks.push((id, name, label)),
            "Audio/Source" => d.sources.push((id, name, label)),
            "Stream/Output/Audio" | "Stream/Input/Audio" => {
                let app = prop(o, "application.name")
                    .or_else(|| prop(o, "node.name"))
                    .unwrap_or("Unknown application")
                    .to_string();
                let title = prop(o, "media.name").unwrap_or("").to_string();
                d.streams
                    .push((id, app, title, class == "Stream/Input/Audio"));
            }
            _ => {}
        }
    }
    d.sinks.sort_by_key(|n| n.0);
    d.sources.sort_by_key(|n| n.0);
    d.streams.sort_by_key(|n| n.0);
    Ok(d)
}

pub fn assemble(d: Dump, read: impl Fn(u32) -> Option<(u16, bool)>) -> AudioState {
    let vol = |id| read(id).unwrap_or((0, false));
    let dev = |(id, name, label): (u32, String, String)| {
        let (percent, muted) = vol(id);
        Device {
            id,
            name,
            label,
            percent,
            muted,
        }
    };
    let id_of = |list: &[(u32, String, String)], name: &Option<String>| {
        let n = name.as_deref()?;
        list.iter().find(|x| x.1 == n).map(|x| x.0)
    };
    let default_sink = id_of(&d.sinks, &d.default_sink);
    let default_source = id_of(&d.sources, &d.default_source);
    AudioState {
        default_sink,
        default_source,
        sinks: d.sinks.into_iter().map(dev).collect(),
        sources: d.sources.into_iter().map(dev).collect(),
        streams: d
            .streams
            .into_iter()
            .map(|(id, app, title, capture)| {
                let (percent, muted) = vol(id);
                Stream {
                    id,
                    app,
                    title,
                    capture,
                    percent,
                    muted,
                }
            })
            .collect(),
    }
}

pub fn read_state() -> Result<AudioState, String> {
    let dump = parse_dump(&run_tool("pw-dump", &[])?)?;
    Ok(assemble(dump, |id| {
        get_volume(&id.to_string()).map(|v| (v.percent, v.muted))
    }))
}

pub const MAX_PERCENT: u16 = 150;

fn limit() -> f64 {
    f64::from(MAX_PERCENT) / 100.0
}

pub fn volume_arg(percent: f64) -> String {
    format!("{:.2}", (percent / 100.0).clamp(0.0, limit()))
}

pub fn set_default(id: u32) -> Result<(), String> {
    run_tool("wpctl", &["set-default", &id.to_string()]).map(|_| ())
}

pub fn set_volume(id: u32, percent: f64) -> Result<(), String> {
    run_tool(
        "wpctl",
        &[
            "set-volume",
            "-l",
            &format!("{:.2}", limit()),
            &id.to_string(),
            &volume_arg(percent),
        ],
    )
    .map(|_| ())
}

pub fn toggle_mute(target: &str) -> Result<Vol, String> {
    run_tool("wpctl", &["set-mute", target, "toggle"])?;
    get_volume(target).ok_or_else(|| format!("wpctl cannot read {target}"))
}

pub fn set_mute(id: u32, on: bool) -> Result<(), String> {
    run_tool(
        "wpctl",
        &["set-mute", &id.to_string(), if on { "1" } else { "0" }],
    )
    .map(|_| ())
}

pub fn event_kind(line: &str) -> Option<&str> {
    let rest = line.split_once(" on ")?.1;
    rest.split([' ', '#']).next().filter(|k| !k.is_empty())
}

pub fn sink_event(line: &str) -> bool {
    matches!(event_kind(line), Some("sink" | "server"))
}

pub fn mixer_event(line: &str) -> bool {
    matches!(
        event_kind(line),
        Some("sink" | "source" | "sink-input" | "source-output" | "server")
    )
}

#[derive(Clone)]
pub struct Reader {
    kick: mpsc::Sender<()>,
}

impl Reader {
    pub fn spawn<T: PartialEq + Send + 'static>(
        name: &str,
        read: impl Fn() -> T + Send + 'static,
        mut send: impl FnMut(&T) -> bool + Send + 'static,
    ) -> Reader {
        let (kick, kicked) = mpsc::channel::<()>();
        let spawned = thread::Builder::new().name(name.into()).spawn(move || {
            let mut last: Option<T> = None;
            while kicked.recv().is_ok() {
                while kicked.try_recv().is_ok() {}
                let cur = read();
                if last.as_ref() == Some(&cur) {
                    continue;
                }
                if !send(&cur) {
                    return;
                }
                last = Some(cur);
            }
        });
        if let Err(e) = spawned {
            eprintln!("{name}: cannot start a thread: {e}");
        }
        Reader { kick }
    }

    pub fn refresh(&self) -> bool {
        self.kick.send(()).is_ok()
    }
}

pub async fn subscribe(
    program: &'static str,
    label: &'static str,
    kick: impl Fn() -> bool,
    relevant: impl Fn(&str) -> bool,
) {
    let mut rep = Reporter::new(program, label);
    let mut backoff = Backoff::new();
    loop {
        if !kick() {
            return;
        }
        let started = Instant::now();
        let why = follow(&mut rep, &kick, &relevant).await;
        if started.elapsed() >= Duration::from_secs(3) {
            backoff.reset();
        }
        rep.down(&format!("{why}; retrying"));
        if !kick() {
            return;
        }
        crate::abus::sleep(backoff.next_delay()).await;
    }
}

async fn follow(
    rep: &mut Reporter,
    kick: &impl Fn() -> bool,
    relevant: &impl Fn(&str) -> bool,
) -> String {
    let lines = match Cmd::tool("pactl")
        .map(|c| c.arg("subscribe").env("LC_ALL", "C"))
        .and_then(|c| c.spawn_lines(&CancelToken::new()))
    {
        Ok(l) => l,
        Err(e) => return format!("pactl subscribe failed ({e:#}); package libpulse provides it"),
    };

    let out = match lines
        .stdout_fd()
        .try_clone_to_owned()
        .and_then(|fd| async_io::Async::new(std::fs::File::from(fd)))
    {
        Ok(o) => o,
        Err(e) => return format!("pactl subscribe: {e}"),
    };
    let mut lines = BufReader::new(out).lines();
    let mut seen = false;
    while let Some(Ok(line)) = lines.next().await {
        if !seen {
            seen = true;
            rep.up();
        }
        if relevant(&line) && !kick() {
            break;
        }
    }
    "pactl subscribe ended".into()
}
