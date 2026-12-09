use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sctk::reexports::calloop::LoopHandle;
use sctk::reexports::calloop::channel::{self, Sender};
use sctk::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit as sctk;

pub type Message = Box<dyn Any + Send>;

enum Envelope {
    Now(Message),
    After(Duration, Message),

    Latest(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobFailed {
    pub job: String,

    pub message: String,
}

impl std::fmt::Display for JobFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} failed unexpectedly: {}", self.job, self.message)
    }
}

type Latest = Arc<Mutex<HashMap<&'static str, Message>>>;

#[derive(Clone)]
pub struct Waker {
    tx: Sender<Envelope>,
    latest: Latest,
}

impl Waker {
    pub fn send<T: Any + Send>(&self, msg: T) -> bool {
        self.tx.send(Envelope::Now(Box::new(msg))).is_ok()
    }

    pub fn send_after<T: Any + Send>(&self, delay: Duration, msg: T) -> bool {
        self.tx.send(Envelope::After(delay, Box::new(msg))).is_ok()
    }

    pub fn send_latest<T: Any + Send>(&self, key: &'static str, msg: T) -> bool {
        let fresh = match self.latest.lock() {
            Ok(mut m) => m.insert(key, Box::new(msg)).is_none(),
            Err(_) => return false,
        };

        !fresh || self.tx.send(Envelope::Latest(key)).is_ok()
    }

    pub fn spawn_job<T, F>(&self, name: &str, job: F) -> std::io::Result<()>
    where
        T: Any + Send,
        F: FnOnce() -> T + Send + 'static,
    {
        let w = self.clone();
        let label = name.to_string();
        std::thread::Builder::new()
            .name(name.chars().take(15).collect())
            .spawn(move || {
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)) {
                    Ok(v) => w.send(v),
                    Err(p) => {
                        let message = p
                            .downcast_ref::<&str>()
                            .map(|s| s.to_string())
                            .or_else(|| p.downcast_ref::<String>().cloned())
                            .unwrap_or_else(|| "panic".into());
                        w.send(JobFailed {
                            job: label,
                            message,
                        })
                    }
                };
            })
            .map(|_| ())
    }
}

pub(crate) fn attach<D: 'static>(
    handle: &LoopHandle<'static, D>,
    deliver: impl Fn(&mut D, Message) + Clone + 'static,
) -> Result<Waker, String> {
    let (tx, rx) = channel::channel::<Envelope>();
    let h = handle.clone();
    let latest: Latest = Arc::default();
    let store = latest.clone();
    handle
        .insert_source(rx, move |ev, _, d| {
            let channel::Event::Msg(env) = ev else { return };
            match env {
                Envelope::Now(m) => deliver(d, m),
                Envelope::Latest(key) => {
                    let m = store.lock().ok().and_then(|mut s| s.remove(key));
                    if let Some(m) = m {
                        deliver(d, m);
                    }
                }
                Envelope::After(delay, m) => {
                    let deliver = deliver.clone();
                    let mut m = Some(m);
                    let r = h.insert_source(Timer::from_duration(delay), move |_, _, d| {
                        if let Some(m) = m.take() {
                            deliver(d, m);
                        }
                        TimeoutAction::Drop
                    });
                    if let Err(e) = r {
                        eprintln!("rot-ui: delayed message dropped: {e}");
                    }
                }
            }
        })
        .map_err(|e| format!("waker channel: {e}"))?;
    Ok(Waker { tx, latest })
}
