

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use futures_lite::StreamExt;
use futures_lite::io::{AsyncBufReadExt, BufReader};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

use crate::backend::{Backoff, Reporter};

pub const DEFAULT_SINK: &str = "@DEFAULT_AUDIO_SINK@";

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

pub fn event_kind(line: &str) -> Option<&str> {
    let rest = line.split_once(" on ")?.1;
    rest.split([' ', '#']).next().filter(|k| !k.is_empty())
}

pub fn sink_event(line: &str) -> bool {
    matches!(event_kind(line), Some("sink" | "server"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sink_and_server_events_concern_the_volume() {
        assert!(sink_event("Event 'change' on sink #52"));
        assert!(sink_event("Event 'change' on server #0"));
        assert!(!sink_event("Event 'change' on source #3"));
        assert!(!sink_event("Event 'new' on sink-input #9"));
    }

    #[test]
    fn a_burst_of_kicks_is_one_read_and_only_changes_are_sent() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        let (tx, rx) = mpsc::channel();
        let reads = Arc::new(AtomicU32::new(0));
        let r2 = reads.clone();
        let reader = Reader::spawn(
            "test reader",
            move || r2.fetch_add(1, Ordering::SeqCst) / 100,
            move |v: &u32| tx.send(*v).is_ok(),
        );
        assert!(reader.refresh());
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(0));
        reader.refresh();
        reader.refresh();

        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        assert!(reads.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn wpctl_output_parses() {
        assert_eq!(
            parse_wpctl("Volume: 0.45\n"),
            Some(Vol {
                percent: 45,
                muted: false
            })
        );
        assert_eq!(
            parse_wpctl("Volume: 1.20 [MUTED]\n"),
            Some(Vol {
                percent: 120,
                muted: true
            })
        );
        assert_eq!(parse_wpctl("Volume: abc"), None);
        assert_eq!(parse_wpctl(""), None);
        assert_eq!(parse_wpctl("Volume: -1"), None);
    }

    #[test]
    fn event_kinds() {
        assert_eq!(event_kind("Event 'change' on sink #52"), Some("sink"));
        assert_eq!(
            event_kind("Event 'new' on sink-input #9"),
            Some("sink-input")
        );
        assert_eq!(event_kind("Event 'change' on server #0"), Some("server"));
        assert_eq!(event_kind("nonsense"), None);
    }
}
