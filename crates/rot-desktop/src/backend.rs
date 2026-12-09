

use std::time::Duration;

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

    pub fn next_delay(&mut self) -> Duration {
        let d = self.next;
        self.next = (self.next * 2).min(Backoff::MAX);
        d
    }

    pub fn reset(&mut self) {
        self.next = Backoff::MIN;
    }
}

pub struct Reporter {
    program: &'static str,
    label: &'static str,
    up: Option<bool>,
}

impl Reporter {
    pub fn new(program: &'static str, label: &'static str) -> Reporter {
        Reporter {
            program,
            label,
            up: None,
        }
    }

    pub fn up(&mut self) {
        if self.up == Some(false) {
            eprintln!("{}: {} back: backend available", self.program, self.label);
        }
        self.up = Some(true);
    }

    pub fn down(&mut self, why: &str) {
        if self.up != Some(false) {
            eprintln!("{}: {} unavailable: {why}", self.program, self.label);
        }
        self.up = Some(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reporter_tracks_changes() {
        let mut rep = Reporter::new("t", "x");
        rep.down("down");
        assert_eq!(rep.up, Some(false));
        rep.up();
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
