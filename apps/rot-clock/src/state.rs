//! `~/.local/state/rot/clock/state.toml`: places, alarms and timers.
//!
//! The app is the only writer, except that ring mode (`rot-clock --ring`)
//! marks a one-shot alarm or a finished timer. Every change is a
//! read-modify-write under a lock (`Store::update`), so the two never lose
//! each other's edits.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub const SCHEMA: u32 = 1;
const MAX_PLACES: usize = 64;
const MAX_LABEL: usize = 80;

/// A weekday an alarm repeats on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Day {
    pub const ALL: [Day; 7] = [
        Day::Mon,
        Day::Tue,
        Day::Wed,
        Day::Thu,
        Day::Fri,
        Day::Sat,
        Day::Sun,
    ];

    /// 0 = Monday.
    pub fn index(self) -> usize {
        Day::ALL.iter().position(|d| *d == self).unwrap_or(0)
    }

    /// The three-letter name `OnCalendar=` takes.
    pub fn systemd(self) -> &'static str {
        match self {
            Day::Mon => "Mon",
            Day::Tue => "Tue",
            Day::Wed => "Wed",
            Day::Thu => "Thu",
            Day::Fri => "Fri",
            Day::Sat => "Sat",
            Day::Sun => "Sun",
        }
    }

    pub fn of(w: jiff::civil::Weekday) -> Day {
        match w {
            jiff::civil::Weekday::Monday => Day::Mon,
            jiff::civil::Weekday::Tuesday => Day::Tue,
            jiff::civil::Weekday::Wednesday => Day::Wed,
            jiff::civil::Weekday::Thursday => Day::Thu,
            jiff::civil::Weekday::Friday => Day::Fri,
            jiff::civil::Weekday::Saturday => Day::Sat,
            jiff::civil::Weekday::Sunday => Day::Sun,
        }
    }
}

/// One alarm. Without `days` it rings once, on `date`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Alarm {
    pub id: String,
    pub hour: u8,
    pub minute: u8,
    pub days: Vec<Day>,
    /// The day a one-shot alarm rings, `YYYY-MM-DD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub label: String,
    pub snooze_minutes: u32,
    pub ring_minutes: u32,
    pub enabled: bool,
}

impl Default for Alarm {
    fn default() -> Self {
        Alarm {
            id: String::new(),
            hour: 7,
            minute: 0,
            days: Vec::new(),
            date: None,
            label: String::new(),
            snooze_minutes: 10,
            ring_minutes: 5,
            enabled: true,
        }
    }
}

impl Alarm {
    pub fn once_date(&self) -> Option<jiff::civil::Date> {
        self.date.as_deref().and_then(|d| d.parse().ok())
    }

    /// The label, or "Alarm".
    pub fn title(&self) -> &str {
        if self.label.is_empty() {
            "Alarm"
        } else {
            &self.label
        }
    }
}

/// Where a timer is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Not started: the whole time remains.
    Idle,
    Running,
    Paused,
    Finished,
}

/// A countdown. `deadline` (Unix seconds) is the authority while it runs;
/// `remaining_secs` while it does not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Timer {
    pub id: String,
    pub label: String,
    pub total_secs: u64,
    pub running: bool,
    pub deadline: i64,
    pub remaining_secs: u64,
}

impl Default for Timer {
    fn default() -> Self {
        Timer {
            id: String::new(),
            label: String::new(),
            total_secs: 60,
            running: false,
            deadline: 0,
            remaining_secs: 60,
        }
    }
}

impl Timer {
    pub fn new(id: String, label: String, total_secs: u64) -> Timer {
        Timer {
            id,
            label,
            total_secs,
            running: false,
            deadline: 0,
            remaining_secs: total_secs,
        }
    }

    pub fn remaining(&self, now: i64) -> u64 {
        if self.running {
            u64::try_from(self.deadline.saturating_sub(now)).unwrap_or(0)
        } else {
            self.remaining_secs
        }
    }

    pub fn phase(&self, now: i64) -> Phase {
        let left = self.remaining(now);
        if left == 0 {
            Phase::Finished
        } else if self.running {
            Phase::Running
        } else if left >= self.total_secs {
            Phase::Idle
        } else {
            Phase::Paused
        }
    }

    /// 1.0 = the whole time remains.
    pub fn fraction(&self, now: i64) -> f32 {
        if self.total_secs == 0 {
            return 0.0;
        }
        (self.remaining(now) as f64 / self.total_secs as f64).clamp(0.0, 1.0) as f32
    }

    /// Start or resume; a finished timer starts again from the top.
    pub fn start(&mut self, now: i64) {
        if self.phase(now) == Phase::Finished {
            self.running = false;
            self.remaining_secs = self.total_secs;
        }
        let left = self.remaining(now);
        self.deadline = now.saturating_add(i64::try_from(left).unwrap_or(i64::MAX));
        self.remaining_secs = left;
        self.running = true;
    }

    pub fn pause(&mut self, now: i64) {
        self.remaining_secs = self.remaining(now);
        self.running = false;
    }

    pub fn reset(&mut self) {
        self.running = false;
        self.remaining_secs = self.total_secs;
    }

    /// The deadline passed (ring mode, or a restart after a power off).
    pub fn finish(&mut self) {
        self.running = false;
        self.remaining_secs = 0;
    }

    pub fn title(&self) -> String {
        if self.label.is_empty() {
            rot_core::fmt::duration(self.total_secs)
        } else {
            self.label.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct State {
    pub schema: u32,
    /// IANA zone names, in the order shown.
    pub places: Vec<String>,
    pub alarms: Vec<Alarm>,
    pub timers: Vec<Timer>,
}

impl Default for State {
    fn default() -> Self {
        State {
            schema: SCHEMA,
            places: Vec::new(),
            alarms: Vec::new(),
            timers: Vec::new(),
        }
    }
}

/// Ids are random u64 hex and the only thing a unit name contains.
pub fn new_id() -> String {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        b = (n as u64).to_le_bytes();
    }
    format!("{:016x}", u64::from_le_bytes(b))
}

/// Whether `s` can be an id (what a unit name and argv may carry).
pub fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Single-line label of bounded length.
pub fn clean_label(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_LABEL)
        .collect()
}

impl State {
    /// Drop what cannot be used (a hand-edited file): bad ids, times out of
    /// range, duplicate places. Alarms keep their order, days are sorted.
    pub fn sanitize(&mut self) {
        self.places.retain(|p| !p.is_empty() && p.len() <= 64);
        let mut seen = std::collections::HashSet::new();
        self.places.retain(|p| seen.insert(p.clone()));
        self.places.truncate(MAX_PLACES);
        let mut ids = std::collections::HashSet::new();
        self.alarms.retain(|a| {
            valid_id(&a.id) && a.hour < 24 && a.minute < 60 && ids.insert(a.id.clone())
        });
        for a in &mut self.alarms {
            a.days.sort();
            a.days.dedup();
            a.snooze_minutes = a.snooze_minutes.clamp(1, 60);
            a.ring_minutes = a.ring_minutes.clamp(1, 60);
            a.label = clean_label(&a.label);
        }
        self.timers
            .retain(|t| valid_id(&t.id) && t.total_secs > 0 && ids.insert(t.id.clone()));
        for t in &mut self.timers {
            t.label = clean_label(&t.label);
            t.remaining_secs = t.remaining_secs.min(t.total_secs);
        }
    }

    pub fn parse(text: &str) -> Result<State> {
        let mut s: State = toml::from_str(text).context("parsing state.toml")?;
        if s.schema > SCHEMA {
            bail!(
                "state.toml was written by a newer Rot Clock (schema {}, this version reads up to {SCHEMA})",
                s.schema
            );
        }
        s.schema = SCHEMA;
        s.sanitize();
        Ok(s)
    }

    pub fn alarm_mut(&mut self, id: &str) -> Option<&mut Alarm> {
        self.alarms.iter_mut().find(|a| a.id == id)
    }

    pub fn timer_mut(&mut self, id: &str) -> Option<&mut Timer> {
        self.timers.iter_mut().find(|t| t.id == id)
    }
}

/// The state file with its lock.
pub struct Store {
    dir: PathBuf,
    seen: Option<SystemTime>,
}

impl Store {
    /// `~/.local/state/rot/clock`.
    pub fn open() -> Result<Store> {
        Ok(Store::in_dir(
            rot_sys::fsutil::xdg_state_home()?.join("rot/clock"),
        ))
    }

    pub fn in_dir(dir: PathBuf) -> Store {
        Store { dir, seen: None }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("state.toml")
    }

    fn mtime(&self) -> Option<SystemTime> {
        std::fs::metadata(self.file())
            .and_then(|m| m.modified())
            .ok()
    }

    /// Whether someone else (ring mode) wrote the file since we last read
    /// or wrote it.
    pub fn changed(&self) -> bool {
        // ui-thread-io: local state file
        self.mtime() != self.seen
    }

    /// Call `notify` on a watch thread whenever something in the state
    /// directory changes; the thread ends when `notify` returns false (the
    /// window is gone) or the directory cannot be watched.
    pub fn watch(&self, notify: impl Fn() -> bool + Send + 'static) -> Result<()> {
        use rot_core::watch::{CONFIG, Watcher};
        use std::os::fd::AsRawFd;

        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("creating {}", self.dir.display()))?;
        let mut watcher = Watcher::new()?;
        watcher.add(&self.dir, CONFIG)?;
        std::thread::Builder::new()
            .name("rot-clock-state".into())
            .spawn(move || {
                loop {
                    let mut p = libc::pollfd {
                        fd: watcher.fd().as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    // SAFETY: one valid pollfd.
                    let r = unsafe { libc::poll(&mut p, 1, -1) };
                    if r < 0
                        && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
                    {
                        return;
                    }
                    if !watcher.drain().events.is_empty() && !notify() {
                        return;
                    }
                }
            })?;
        Ok(())
    }

    fn read(&mut self) -> Result<State> {
        self.seen = self.mtime();
        match rot_sys::fsutil::read_opt(&self.file())? {
            Some(text) => State::parse(&text).with_context(|| self.file().display().to_string()),
            None => Ok(State::default()),
        }
    }

    pub fn load(&mut self) -> Result<State> {
        self.read()
    }

    fn lock(&self) -> Result<rot_sys::lock::Lock> {
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("creating {}", self.dir.display()))?;
        let path = self.dir.join("state.lock");
        let mut last = None;
        for _ in 0..100 {
            match rot_sys::lock::Lock::try_acquire(&path) {
                Ok(l) => return Ok(l),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(last.unwrap_or_else(|| anyhow::anyhow!("state is locked")))
    }

    /// Read, change and write the state under the lock; returns the new
    /// state and what `f` returned. A file that cannot be read is never
    /// overwritten.
    pub fn update<R>(&mut self, f: impl FnOnce(&mut State) -> R) -> Result<(State, R)> {
        let _lock = self.lock()?;
        let mut s = self.read()?;
        let r = f(&mut s);
        s.sanitize();
        let text = toml::to_string(&s).context("writing state.toml")?;
        rot_sys::fsutil::atomic_write(&self.file(), text.as_bytes(), 0o600)?;
        self.seen = self.mtime();
        Ok((s, r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rot-clock-{name}-{}", new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn timer_counts_down_from_its_deadline() {
        let mut t = Timer::new("a".into(), String::new(), 300);
        assert_eq!(t.phase(1000), Phase::Idle);
        t.start(1000);
        assert_eq!(t.remaining(1100), 200);
        assert_eq!(t.phase(1100), Phase::Running);
        assert!((t.fraction(1150) - 0.5).abs() < 1e-6);
        t.pause(1100);
        // Paused time does not pass.
        assert_eq!(t.remaining(5000), 200);
        assert_eq!(t.phase(5000), Phase::Paused);
        t.start(5000);
        assert_eq!(t.deadline, 5200);
        assert_eq!(t.phase(5200), Phase::Finished);
        assert_eq!(t.remaining(9999), 0);
        // Starting a finished timer begins again.
        t.start(6000);
        assert_eq!(t.remaining(6000), 300);
        t.reset();
        assert_eq!(t.phase(6000), Phase::Idle);
    }

    #[test]
    fn finish_stops_a_timer_at_zero() {
        let mut t = Timer::new("a".into(), "tea".into(), 60);
        t.start(0);
        t.finish();
        assert_eq!(t.phase(0), Phase::Finished);
        assert!(!t.running);
        assert_eq!(t.title(), "tea");
    }

    #[test]
    fn sanitize_drops_what_units_could_not_name() {
        let mut s = State {
            places: vec!["Europe/Paris".into(), "Europe/Paris".into(), String::new()],
            alarms: vec![
                Alarm {
                    id: "abc".into(),
                    days: vec![Day::Sun, Day::Mon, Day::Sun],
                    ring_minutes: 900,
                    ..Alarm::default()
                },
                Alarm {
                    id: "../x".into(),
                    ..Alarm::default()
                },
                Alarm {
                    id: "def".into(),
                    hour: 24,
                    ..Alarm::default()
                },
            ],
            timers: vec![Timer::new("0".into(), "a\nb".into(), 0)],
            ..State::default()
        };
        s.sanitize();
        assert_eq!(s.places, ["Europe/Paris"]);
        assert_eq!(s.alarms.len(), 1);
        assert_eq!(s.alarms[0].days, [Day::Mon, Day::Sun]);
        assert_eq!(s.alarms[0].ring_minutes, 60);
        assert!(s.timers.is_empty());
    }

    #[test]
    fn ids_are_hex_and_valid() {
        let id = new_id();
        assert_eq!(id.len(), 16);
        assert!(valid_id(&id));
        assert!(!valid_id("../etc"));
        assert!(!valid_id(""));
        assert!(!valid_id("ABC"));
    }

    #[test]
    fn state_round_trips_and_ring_mode_edits_are_seen() {
        let dir = tmp("store");
        let mut app = Store::in_dir(dir.clone());
        let (s, ()) = app
            .update(|s| {
                s.places.push("Asia/Tokyo".into());
                s.alarms.push(Alarm {
                    id: "01".into(),
                    hour: 6,
                    minute: 45,
                    days: vec![Day::Mon, Day::Fri],
                    label: "Gym".into(),
                    ..Alarm::default()
                });
                s.timers.push(Timer::new("02".into(), String::new(), 90));
            })
            .unwrap();
        assert_eq!(app.load().unwrap(), s);
        assert!(!app.changed());
        // Ring mode is another Store on the same directory.
        let mut ring = Store::in_dir(dir.clone());
        ring.update(|s| {
            if let Some(t) = s.timer_mut("02") {
                t.finish();
            }
        })
        .unwrap();
        assert!(app.changed());
        let again = app.load().unwrap();
        assert_eq!(again.timers[0].phase(0), Phase::Finished);
        assert_eq!(again.alarms, s.alarms);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unreadable_file_is_never_overwritten() {
        let dir = tmp("corrupt");
        std::fs::write(dir.join("state.toml"), "alarms = 3 [").unwrap();
        let mut s = Store::in_dir(dir.clone());
        assert!(s.update(|s| s.places.push("UTC".into())).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("state.toml")).unwrap(),
            "alarms = 3 ["
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn newer_schemas_are_refused() {
        assert!(State::parse("schema = 9\n").is_err());
        assert!(State::parse("bogus = 1\n").is_err());
    }
}
