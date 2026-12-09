//! PipeWire through `wpctl`: the one volume reader ([`get_volume`]), the
//! one `pactl subscribe` follower ([`subscribe`]) that says "something
//! about the sound changed", and [`Reader`], the thread that re-reads on
//! such a kick (rot-shell's volume module, Settings' Sound page).

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use futures_lite::StreamExt;
use futures_lite::io::{AsyncBufReadExt, BufReader};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

use crate::backend::{Backoff, Reporter};

/// `wpctl`'s name for the default output.
pub const DEFAULT_SINK: &str = "@DEFAULT_AUDIO_SINK@";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vol {
    pub percent: u16,
    pub muted: bool,
}

/// `wpctl get-volume` output: `Volume: 0.45` or `Volume: 0.45 [MUTED]`.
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

/// The volume of a `wpctl` target (`@DEFAULT_AUDIO_SINK@` or a node id).
pub fn get_volume(target: &str) -> Option<Vol> {
    let out = Cmd::tool("wpctl")
        .ok()?
        .args(["get-volume", target])
        .capture(&CancelToken::new())
        .ok()?;
    out.success().then(|| parse_wpctl(&out.stdout_str()))?
}

/// The object kind of a `pactl subscribe` line (`Event 'change' on
/// sink-input #5` is `sink-input`).
pub fn event_kind(line: &str) -> Option<&str> {
    let rest = line.split_once(" on ")?.1;
    rest.split([' ', '#']).next().filter(|k| !k.is_empty())
}

/// Does a `pactl subscribe` line concern the default output's volume?
pub fn sink_event(line: &str) -> bool {
    matches!(event_kind(line), Some("sink" | "server"))
}

/// Re-reads something slow (`wpctl`, `pw-dump`) off the caller's thread
/// whenever kicked; a burst of kicks is one read, and `send` hears only
/// changes (it returns false once nobody listens, which ends the thread,
/// as does dropping every handle). Cheap to clone.
#[derive(Clone)]
pub struct Reader {
    kick: mpsc::Sender<()>,
}

impl Reader {
    /// Start the reader thread. Nothing is read before the first
    /// [`Reader::refresh`].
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

    /// Ask for a read; never blocks. False once the reader is gone.
    pub fn refresh(&self) -> bool {
        self.kick.send(()).is_ok()
    }
}

/// Follow `pactl subscribe` and call `kick` at every (re)start and end and
/// for every event line `relevant` accepts, so a reader shows the sound
/// server going away and coming back. Retried with [`Backoff`], one log
/// line per state change; returns once `kick` returns false. Async (no
/// thread of its own): the shell runs it on its D-Bus worker, Settings in
/// `async_io::block_on` on a thread.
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

/// One `pactl subscribe` run, until it ends; returns why.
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
    // Only standard output proves the sound server answered; `lines` ends
    // and reaps the child when it goes out of scope.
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

