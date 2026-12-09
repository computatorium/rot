//! The journal: `journalctl -o json --follow` read on a worker thread into
//! a bounded queue; the UI thread drains it only while the Logs tab is
//! shown and the window visible (the worker never wakes the loop
//! otherwise).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rot_ui::Waker;
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Microseconds since the epoch.
    pub ts_us: u64,
    /// 0 (emerg) to 7 (debug).
    pub prio: u8,
    pub unit: String,
    pub message: String,
}

const PRIORITY_NAMES: [&str; 8] = [
    "emerg", "alert", "crit", "err", "warning", "notice", "info", "debug",
];

/// Name of a journal priority; anything above 7 is `debug`.
pub fn priority_name(prio: u8) -> &'static str {
    PRIORITY_NAMES
        .get(usize::from(prio))
        .copied()
        .unwrap_or("debug")
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Raw {
    #[serde(rename = "__REALTIME_TIMESTAMP")]
    ts: Option<Value>,
    #[serde(rename = "PRIORITY")]
    priority: Option<Value>,
    #[serde(rename = "_SYSTEMD_UNIT")]
    unit: Option<Value>,
    #[serde(rename = "_SYSTEMD_USER_UNIT")]
    user_unit: Option<Value>,
    #[serde(rename = "UNIT")]
    about_unit: Option<Value>,
    #[serde(rename = "SYSLOG_IDENTIFIER")]
    ident: Option<Value>,
    #[serde(rename = "_COMM")]
    comm: Option<Value>,
    #[serde(rename = "MESSAGE")]
    message: Option<Value>,
}

/// Journal field values are strings, numbers, or (binary/repeated) arrays.
fn text(v: &Option<Value>) -> Option<String> {
    match v.as_ref()? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Array(a) => {
            let bytes: Option<Vec<u8>> = a
                .iter()
                .map(|x| x.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect();
            match bytes {
                Some(b) => Some(String::from_utf8_lossy(&b).into_owned()),
                None => a.first().and_then(|x| x.as_str()).map(str::to_string),
            }
        }
        _ => None,
    }
}

/// One line of `journalctl -o json`.
pub fn parse_entry(line: &str) -> Option<Entry> {
    let r: Raw = serde_json::from_str(line).ok()?;
    let ts_us = text(&r.ts)?.parse().ok()?;
    let prio = text(&r.priority)
        .and_then(|p| p.parse::<u8>().ok())
        .filter(|p| *p <= 7)
        .unwrap_or(6);
    let unit = [&r.unit, &r.user_unit, &r.about_unit, &r.ident, &r.comm]
        .into_iter()
        .find_map(text)
        .unwrap_or_default();
    let unit = unit.strip_suffix(".service").unwrap_or(&unit).to_string();
    Some(Entry {
        ts_us,
        prio,
        unit,
        message: text(&r.message).unwrap_or_default(),
    })
}

/// What the filter row asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    /// Show entries at this priority or more urgent (7 = everything).
    pub max_prio: u8,
    pub unit: String,
    pub text: String,
}

impl Default for Filter {
    fn default() -> Filter {
        Filter {
            max_prio: 7,
            unit: String::new(),
            text: String::new(),
        }
    }
}

/// ASCII case-insensitive substring test; `needle` is already lower case.
pub fn contains_ci(hay: &str, needle: &str) -> bool {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    n.is_empty() || h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

impl Filter {
    /// `unit` and `text` are lower case (see [`Filter::new`]).
    pub fn matches(&self, e: &Entry) -> bool {
        e.prio <= self.max_prio
            && contains_ci(&e.unit, &self.unit)
            && (self.text.is_empty()
                || contains_ci(&e.message, &self.text)
                || contains_ci(&e.unit, &self.text))
    }

    pub fn new(max_prio: u8, unit: &str, text: &str) -> Filter {
        Filter {
            max_prio,
            unit: unit.trim().to_lowercase(),
            text: text.trim().to_lowercase(),
        }
    }
}

/// The entries kept in memory, numbered by a sequence that never repeats
/// (table row keys), and the sequence numbers the filter lets through.
#[derive(Default)]
pub struct Store {
    entries: VecDeque<Entry>,
    /// Sequence number of `entries[0]`.
    base: u64,
    shown: VecDeque<u64>,
    cap: usize,
    pub filter: Filter,
}

impl Store {
    pub fn new(cap: usize) -> Store {
        Store {
            cap: cap.max(1),
            ..Store::default()
        }
    }

    pub fn len(&self) -> usize {
        self.shown.len()
    }

    pub fn total(&self) -> usize {
        self.entries.len()
    }

    pub fn push(&mut self, e: Entry) {
        let seq = self.base + self.entries.len() as u64;
        if self.filter.matches(&e) {
            self.shown.push_back(seq);
        }
        self.entries.push_back(e);
        while self.entries.len() > self.cap {
            self.entries.pop_front();
            self.base += 1;
        }
        while self.shown.front().is_some_and(|s| *s < self.base) {
            self.shown.pop_front();
        }
    }

    pub fn set_filter(&mut self, f: Filter) {
        self.filter = f;
        self.shown = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.filter.matches(e))
            .map(|(i, _)| self.base + i as u64)
            .collect();
    }

    pub fn clear(&mut self) {
        self.base += self.entries.len() as u64;
        self.entries.clear();
        self.shown.clear();
    }

    /// Sequence number (row key) of shown row `row`; `u64::MAX` past the end.
    pub fn key(&self, row: usize) -> u64 {
        self.shown.get(row).copied().unwrap_or(u64::MAX)
    }

    pub fn row_of(&self, seq: u64) -> Option<usize> {
        self.shown.binary_search(&seq).ok()
    }

    pub fn entry(&self, seq: u64) -> Option<&Entry> {
        self.entries.get(seq.checked_sub(self.base)? as usize)
    }

    pub fn row(&self, row: usize) -> Option<&Entry> {
        self.entry(*self.shown.get(row)?)
    }
}

/// Arrival of new entries (sent to the UI thread).
pub struct Wake;

/// The journal reader failed or ended.
pub struct Ended(pub String);

struct Shared {
    queue: Mutex<VecDeque<Entry>>,
    /// The UI wants to be woken for new entries.
    active: AtomicBool,
    /// A [`Wake`] is on its way.
    pending: AtomicBool,
    cap: usize,
}

/// The running `journalctl` and the queue it fills.
pub struct Feed {
    shared: Arc<Shared>,
    child: Arc<Mutex<Child>>,
}

impl Feed {
    /// Start following the journal; `lines` is the history read first.
    pub fn start(waker: Waker, lines: usize, cap: usize) -> Result<Feed, String> {
        let mut child = Command::new("journalctl")
            .args(["-o", "json", "--follow", "--no-pager", "-n"])
            .arg(lines.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot run journalctl: {e}"))?;
        let out = child.stdout.take().ok_or("journalctl has no output")?;
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            active: AtomicBool::new(false),
            pending: AtomicBool::new(false),
            cap,
        });
        let child = Arc::new(Mutex::new(child));
        let s = shared.clone();
        let c = child.clone();
        let started = std::thread::Builder::new()
            .name("rot-monitor journal".into())
            .spawn(move || {
                for line in BufReader::new(out).lines() {
                    let Ok(line) = line else { break };
                    let Some(e) = parse_entry(&line) else {
                        continue;
                    };
                    {
                        let mut q = s.queue.lock().unwrap_or_else(|p| p.into_inner());
                        q.push_back(e);
                        while q.len() > s.cap {
                            q.pop_front();
                        }
                    }
                    if s.active.load(Ordering::Acquire) && !s.pending.swap(true, Ordering::AcqRel) {
                        if !waker.send(Wake) {
                            return;
                        }
                        // At most ~16 wakeups a second during a flood; the
                        // pipe buffers what arrives meanwhile.
                        std::thread::sleep(Duration::from_millis(60));
                    }
                }
                let status = c
                    .lock()
                    .ok()
                    .and_then(|mut c| c.wait().ok())
                    .map_or_else(|| "unknown".to_string(), |s| s.to_string());
                waker.send(Ended(format!("journalctl ended ({status})")));
            });
        if let Err(e) = started {
            return Err(format!("cannot start the journal reader: {e}"));
        }
        Ok(Feed { shared, child })
    }

    /// Wake the UI for new entries (the Logs tab is shown and visible), or
    /// not.
    pub fn set_active(&self, on: bool) {
        self.shared.active.store(on, Ordering::Release);
    }

    /// Take everything queued; entries arriving later wake the UI again.
    pub fn drain(&self) -> Vec<Entry> {
        self.shared.pending.store(false, Ordering::Release);
        let mut q = self.shared.queue.lock().unwrap_or_else(|p| p.into_inner());
        q.drain(..).collect()
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"__REALTIME_TIMESTAMP":"1700000000123456","PRIORITY":"3","_SYSTEMD_UNIT":"sshd.service","SYSLOG_IDENTIFIER":"sshd","MESSAGE":"Failed password for root","_PID":"42"}"#;

    #[test]
    fn parses_a_regular_entry() {
        let e = parse_entry(LINE).unwrap();
        assert_eq!(
            e,
            Entry {
                ts_us: 1_700_000_000_123_456,
                prio: 3,
                unit: "sshd".into(),
                message: "Failed password for root".into()
            }
        );
    }

    #[test]
    fn falls_back_for_unit_priority_and_binary_messages() {
        // No unit: the syslog identifier; no priority: info.
        let e = parse_entry(
            r#"{"__REALTIME_TIMESTAMP":"5","SYSLOG_IDENTIFIER":"kernel","MESSAGE":"usb 1-1: new device"}"#,
        )
        .unwrap();
        assert_eq!((e.unit.as_str(), e.prio), ("kernel", 6));
        // Binary MESSAGE is an array of byte values; repeated fields arrays of strings.
        let e = parse_entry(
            r#"{"__REALTIME_TIMESTAMP":"5","PRIORITY":"9","_COMM":["a","b"],"MESSAGE":[104,105,255]}"#,
        )
        .unwrap();
        assert_eq!(e.message, "hi\u{fffd}");
        assert_eq!((e.unit.as_str(), e.prio), ("a", 6));
        // No message at all; no timestamp is not an entry; garbage is skipped.
        assert_eq!(
            parse_entry(r#"{"__REALTIME_TIMESTAMP":"7","MESSAGE":null}"#)
                .unwrap()
                .message,
            ""
        );
        assert!(parse_entry(r#"{"MESSAGE":"x"}"#).is_none());
        assert!(parse_entry("-- cursor --").is_none());
    }

    fn e(ts: u64, prio: u8, unit: &str, msg: &str) -> Entry {
        Entry {
            ts_us: ts,
            prio,
            unit: unit.into(),
            message: msg.into(),
        }
    }

    #[test]
    fn filter_by_priority_unit_and_text() {
        let a = e(1, 3, "sshd", "Failed password");
        let b = e(2, 6, "cron", "job started");
        assert!(Filter::default().matches(&a));
        assert!(Filter::new(3, "", "").matches(&a));
        assert!(!Filter::new(3, "", "").matches(&b));
        assert!(Filter::new(7, "SSH", "").matches(&a));
        assert!(!Filter::new(7, "ssh", "").matches(&b));
        assert!(Filter::new(7, "", "PASSWORD").matches(&a));
        // The text filter also searches the unit.
        assert!(Filter::new(7, "", "cron").matches(&b));
    }

    #[test]
    fn store_is_bounded_numbers_rows_and_refilters() {
        let mut s = Store::new(3);
        for i in 0..5u64 {
            s.push(e(i, (i % 2) as u8 * 4, "u", &format!("m{i}")));
        }
        // Capacity 3: entries 2, 3, 4 remain with their original numbers.
        assert_eq!(s.total(), 3);
        assert_eq!(s.len(), 3);
        assert_eq!(s.key(0), 2);
        assert_eq!(s.row(0).unwrap().message, "m2");
        assert_eq!(s.row_of(4), Some(2));
        assert_eq!(s.row_of(1), None);
        s.set_filter(Filter::new(0, "", ""));
        assert_eq!(s.len(), 2);
        assert_eq!((s.key(0), s.key(1)), (2, 4));
        // New entries obey the active filter.
        s.push(e(9, 5, "u", "quiet"));
        s.push(e(10, 0, "u", "loud"));
        assert_eq!(s.row(s.len() - 1).unwrap().message, "loud");
        assert_eq!(s.len(), 2, "m2 (seq 2) fell out of the ring, m4 stays");
        s.clear();
        assert_eq!(s.len(), 0);
        s.push(e(11, 0, "u", "after"));
        assert_eq!(s.key(0), 7, "numbers never repeat after a clear");
    }
}
