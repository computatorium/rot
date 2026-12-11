use std::time::{Duration, Instant};

use rot_sys::pam::{self, Failure, Prompt};
use rot_sys::secret::Secret;

const PASSWORD: &str = "rot-lock";
const FINGER: &str = "rot-lock-fingerprint";
const QUICK: Duration = Duration::from_secs(2);

pub struct Checked {
    pub result: Result<(), Failure>,
    pub said: Vec<String>,
}

pub fn password(user: &str, secret: Secret) -> Checked {
    let mut given = Some(secret);
    let mut said = Vec::new();
    let result = pam::authenticate(PASSWORD, user, |p| match p {
        Prompt::Secret(_) => given.take(),
        Prompt::Visible(_) => None,
        Prompt::Info(t) | Prompt::Error(t) => {
            let t = t.trim();
            if !t.is_empty() {
                said.push(t.to_string());
            }
            None
        }
    });
    Checked { result, said }
}

pub struct Touched {
    pub result: Result<(), Failure>,
    pub quick: bool,
}

pub fn finger(user: &str, say: impl Fn(String)) -> Touched {
    let started = Instant::now();
    let result = pam::authenticate(FINGER, user, |p| {
        if let Prompt::Info(t) | Prompt::Error(t) = p {
            let t = t.trim();
            if !t.is_empty() {
                say(t.to_string());
            }
        }
        None
    });
    Touched {
        result,
        quick: started.elapsed() < QUICK,
    }
}
