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
