//! Resilient backends: every worker survives its service going away or not
//! being there yet. A lost connection or ended stream is retried with
//! capped exponential backoff ([`Backoff`], 1 s to 30 s, reset once the
//! backend works) and one line is logged per state change, not per retry
//! ([`Reporter`]). D-Bus services are the business of [`crate::abus`];
//! `pactl` has no bus to watch, so a missing or ended `pactl subscribe` is
//! the one place that retries on a thread's backoff clock
//! ([`supervise_pactl`]).

use std::thread;
use std::time::{Duration, Instant};

use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Stream};

/// Capped exponential delay between attempts: 1 s, 2 s, 4 s … 30 s.
#[derive(Clone, Debug)]
pub struct Backoff {
    next: Duration,
}

impl Default for Backoff {
    fn default() -> Backoff {
        Backoff::new()
    }
}

impl Backoff {
    pub const MIN: Duration = Duration::from_secs(1);
    pub const MAX: Duration = Duration::from_secs(30);

    pub fn new() -> Backoff {
        Backoff { next: Backoff::MIN }
    }

    /// The delay before the next attempt (the one after is longer).
    pub fn next_delay(&mut self) -> Duration {
        let d = self.next;
        self.next = (self.next * 2).min(Backoff::MAX);
        d
    }

    /// The backend worked: start again from the shortest delay.
    pub fn reset(&mut self) {
        self.next = Backoff::MIN;
    }
}

/// Tracks whether a backend is up, logging each change once.
pub struct Reporter {
    program: &'static str,
    label: &'static str,
    up: Option<bool>,
    backoff: Backoff,
}

impl Reporter {
    pub fn new(program: &'static str, label: &'static str) -> Reporter {
        Reporter {
            program,
            label,
            up: None,
            backoff: Backoff::new(),
        }
    }

    /// The backend works.
    pub fn up(&mut self) {
        self.backoff.reset();
        if self.up == Some(false) {
            eprintln!("{}: {} back: backend available", self.program, self.label);
        }
        self.up = Some(true);
    }

    /// The backend is unavailable; logs only when that is news.
    pub fn down(&mut self, why: &str) {
        if self.up != Some(false) {
            eprintln!("{}: {} unavailable: {why}", self.program, self.label);
        }
        self.up = Some(false);
    }
}

/// Run `attempt` until it returns `Ok` (the UI loop is gone). An `Err` ends
/// the attempt: `hide` empties the module or page (false: nobody listens,
/// stop) and the next attempt follows after the backoff delay.
pub fn supervise(
    program: &'static str,
    label: &'static str,
    mut hide: impl FnMut() -> bool,
    mut attempt: impl FnMut(&mut Reporter) -> Result<(), String>,
) {
    let mut rep = Reporter::new(program, label);
    loop {
        match attempt(&mut rep) {
            Ok(()) => return,
            Err(why) => {
                rep.down(&format!("{why}; retrying"));
                if !hide() {
                    return;
                }
            }
        }
        thread::sleep(rep.backoff.next_delay());
    }
}

/// Run `pactl subscribe` and call `kick` once at every (re)start and end
/// and for every event line `relevant` accepts; `kick` returns false once
/// nobody listens. Retried on the backoff clock.
pub fn supervise_pactl(
    program: &'static str,
    label: &'static str,
    kick: impl Fn() -> bool,
    relevant: impl Fn(&str) -> bool,
) {
    supervise(
        program,
        label,
        // Hiding is the reader's job: ask it to look again.
        &kick,
        |rep| {
            if !kick() {
                return Err("the program is gone".to_string());
            }
            if rot_sys::tools::find("pactl").is_none() {
                return Err("pactl not found".into());
            }
            let cmd = Cmd::tool("pactl")
                .map_err(|e| e.to_string())?
                .arg("subscribe");
            let started = Instant::now();
            let mut seen = false;
            let r = cmd.stream(&CancelToken::new(), |stream, line| {
                if heard(stream, &mut seen, rep) && relevant(line) {
                    let _ = kick();
                }
            });
            if started.elapsed() >= Duration::from_secs(3) {
                rep.up();
            }
            match r {
                Ok(_) => Err("pactl subscribe ended".into()),
                Err(e) => Err(format!("pactl subscribe failed ({e:#})")),
            }
        },
    );
}

/// A line of `pactl subscribe`. Only standard output proves the sound
/// server answered: a failure to connect is one line on standard error, and
/// counting it would call the backend up (resetting the backoff) on every
/// retry. Marks the backend up on the first event; false for error output.
fn heard(stream: Stream, seen: &mut bool, rep: &mut Reporter) -> bool {
    if stream != Stream::Stdout {
        return false;
    }
    if !*seen {
        *seen = true;
        rep.up();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_standard_output_marks_pactl_up() {
        let mut rep = Reporter::new("t", "x");
        let mut seen = false;
        rep.down("down");
        assert!(!heard(Stream::Stderr, &mut seen, &mut rep));
        assert!(!seen);
        assert_eq!(rep.up, Some(false));
        assert!(heard(Stream::Stdout, &mut seen, &mut rep));
        assert_eq!(rep.up, Some(true));
    }

    #[test]
    fn backoff_doubles_to_a_cap_and_resets() {
        let mut b = Backoff::new();
        let secs: Vec<u64> = (0..8).map(|_| b.next_delay().as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 30, 30, 30]);
        b.reset();
        assert_eq!(b.next_delay(), Backoff::MIN);
        assert_eq!(b.next_delay().as_secs(), 2);
    }
}
