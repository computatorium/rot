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

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn time_accumulates_over_runs() {
        let t0 = Instant::now();
        let mut w = Stopwatch::default();
        assert!(w.is_zero());
        w.start(t0);
        w.start(at(t0, 500)); // already running: unchanged
        assert_eq!(w.elapsed(at(t0, 1000)), Duration::from_millis(1000));
        w.stop(at(t0, 1000));
        assert_eq!(w.elapsed(at(t0, 9000)), Duration::from_millis(1000));
        w.toggle(at(t0, 9000));
        assert_eq!(w.elapsed(at(t0, 9500)), Duration::from_millis(1500));
        w.reset();
        assert!(w.is_zero());
        assert_eq!(w.elapsed(at(t0, 9500)), Duration::ZERO);
    }

    #[test]
    fn laps_need_a_running_stopwatch() {
        let t0 = Instant::now();
        let mut w = Stopwatch::default();
        assert!(!w.lap(t0));
        w.start(t0);
        assert!(w.lap(at(t0, 1000)));
        w.stop(at(t0, 1500));
        assert!(!w.lap(at(t0, 1600)));
        assert_eq!(w.lap_count(), 1);
    }

    #[test]
    fn laps_compare_with_the_best() {
        let t0 = Instant::now();
        let mut w = Stopwatch::default();
        w.start(t0);
        assert!(w.laps().is_empty());
        w.lap(at(t0, 12_340));
        // A single lap has nothing to compare with.
        assert_eq!(w.laps()[0].vs_best_ms, None);
        w.lap(at(t0, 22_340)); // 10.00 s: best
        w.lap(at(t0, 36_090)); // 13.75 s
        let l = w.laps();
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].time, Duration::from_millis(12_340));
        assert_eq!(l[1].time, Duration::from_millis(10_000));
        assert_eq!(l[2].total, Duration::from_millis(36_090));
        assert_eq!(
            l.iter().map(|l| l.vs_best_ms).collect::<Vec<_>>(),
            [Some(2340), Some(0), Some(3750)]
        );
    }

    #[test]
    fn display_has_centiseconds_and_hours() {
        assert_eq!(text(Duration::ZERO), "00:00.00");
        assert_eq!(text(Duration::from_millis(754_560)), "12:34.56");
        assert_eq!(text(Duration::from_millis(3_723_450)), "1:02:03.45");
        assert_eq!(text(Duration::from_millis(9)), "00:00.00");
        assert_eq!(vs_best_text(0), "best");
        assert_eq!(vs_best_text(2340), "+2.34 s");
        assert_eq!(vs_best_text(50), "+0.05 s");
    }

    #[test]
    fn copied_laps_are_tab_separated() {
        let laps = vec![
            Lap {
                n: 1,
                time: Duration::from_millis(1000),
                total: Duration::from_millis(1000),
                vs_best_ms: Some(0),
            },
            Lap {
                n: 2,
                time: Duration::from_millis(2500),
                total: Duration::from_millis(3500),
                vs_best_ms: Some(1500),
            },
        ];
        assert_eq!(
            laps_text(&laps),
            "Lap\tLap time\tTotal\tvs best\n1\t00:01.00\t00:01.00\tbest\n2\t00:02.50\t00:03.50\t+1.50 s\n"
        );
    }
}
