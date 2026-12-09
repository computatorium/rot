//! The stopwatch: in-app only (like GNOME Clocks), timed with the monotonic
//! clock; nothing here reads the clock itself, so it is testable.

use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub struct Stopwatch {
    /// Time counted before the current run.
    base: Duration,
    started: Option<Instant>,
    /// Elapsed time at each lap press.
    marks: Vec<Duration>,
}

/// One row of the laps table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lap {
    /// 1-based.
    pub n: usize,
    pub time: Duration,
    pub total: Duration,
    /// Milliseconds slower than the best lap (0 for the best lap), once
    /// there is more than one lap.
    pub vs_best_ms: Option<i64>,
}

impl Stopwatch {
    pub fn running(&self) -> bool {
        self.started.is_some()
    }

    pub fn is_zero(&self) -> bool {
        self.base.is_zero() && self.started.is_none() && self.marks.is_empty()
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.base
            + self
                .started
                .map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }

    pub fn start(&mut self, now: Instant) {
        self.started.get_or_insert(now);
    }

    pub fn stop(&mut self, now: Instant) {
        if let Some(s) = self.started.take() {
            self.base += now.saturating_duration_since(s);
        }
    }

    pub fn toggle(&mut self, now: Instant) {
        if self.running() {
            self.stop(now);
        } else {
            self.start(now);
        }
    }

    /// Record a lap; only while running. False when it did nothing.
    pub fn lap(&mut self, now: Instant) -> bool {
        if !self.running() {
            return false;
        }
        let t = self.elapsed(now);
        self.marks.push(t);
        true
    }

    pub fn reset(&mut self) {
        *self = Stopwatch::default();
    }

    pub fn lap_count(&self) -> usize {
        self.marks.len()
    }

    /// Laps in the order pressed.
    pub fn laps(&self) -> Vec<Lap> {
        let mut prev = Duration::ZERO;
        let times: Vec<(Duration, Duration)> = self
            .marks
            .iter()
            .map(|t| {
                let lap = t.saturating_sub(prev);
                prev = *t;
                (lap, *t)
            })
            .collect();
        let best = times.iter().map(|(l, _)| *l).min();
        times
            .iter()
            .enumerate()
            .map(|(i, (lap, total))| Lap {
                n: i + 1,
                time: *lap,
                total: *total,
                vs_best_ms: best
                    .filter(|_| times.len() > 1)
                    .map(|b| ms(lap.saturating_sub(b))),
            })
            .collect()
    }
}

fn ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// `12:34.56`, or `1:02:03.45` from one hour on.
pub fn text(d: Duration) -> String {
    let cs = d.as_millis() / 10;
    let (s, cs) = (cs / 100, cs % 100);
    let (m, s) = (s / 60, s % 60);
    if m >= 60 {
        format!("{}:{:02}:{s:02}.{cs:02}", m / 60, m % 60)
    } else {
        format!("{m:02}:{s:02}.{cs:02}")
    }
}

/// `+1.25 s`, or `best` for the fastest lap.
pub fn vs_best_text(vs_best_ms: i64) -> String {
    if vs_best_ms == 0 {
        "best".to_owned()
    } else {
        format!("+{}.{:02} s", vs_best_ms / 1000, vs_best_ms % 1000 / 10)
    }
}

/// The laps as tab-separated text for a spreadsheet or a message.
pub fn laps_text(laps: &[Lap]) -> String {
    let mut out = String::from("Lap\tLap time\tTotal\tvs best\n");
    for l in laps {
        let vs = l.vs_best_ms.map_or(String::new(), vs_best_text);
        out.push_str(&format!(
            "{}\t{}\t{}\t{vs}\n",
            l.n,
            text(l.time),
            text(l.total)
        ));
    }
    out
}

