//! Delivering work to the UI thread from anywhere.
//!
//! [`run`](crate::run) hands the app a [`Waker`] in [`App::start`]
//! (crate::App::start). Worker threads (and the app itself) call
//! [`Waker::send`]; the loop wakes, calls [`App::message`](crate::App::message)
//! on the UI thread and repaints. [`Waker::send_after`] delivers after a
//! delay with a calloop timer (debouncing, timeouts);
//! [`Waker::send_latest`] coalesces bursts (only the newest message per
//! key is delivered); [`Waker::spawn_job`] runs a closure on a named
//! thread and delivers its result, or a [`JobFailed`] if it panicked.
//!
//! Messages are `Box<dyn Any + Send>`; the app downcasts to its own type:
//!
//! ```no_run
//! use rot_ui::{App, Event, Message, Ui, Waker};
//!
//! struct Done(Result<String, String>);
//!
//! struct Worker;
//! impl App for Worker {
//!     fn start(&mut self, _ui: &mut Ui, waker: Waker) {
//!         std::thread::spawn(move || {
//!             let out = rot_sys::process::Cmd::tool("uname")
//!                 .and_then(|c| c.capture(&rot_sys::cancel::CancelToken::new()));
//!             waker.send(Done(
//!                 out.map(|o| o.stdout_str()).map_err(|e| format!("{e:#}")),
//!             ));
//!         });
//!     }
//!     fn message(&mut self, ui: &mut Ui, msg: Message) {
//!         if let Ok(done) = msg.downcast::<Done>() {
//!             let _ = done.0; // update widgets here
//!             ui.quit();
//!         }
//!     }
//!     fn event(&mut self, _ui: &mut Ui, _e: Event) {}
//! }
//! ```

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sctk::reexports::calloop::LoopHandle;
use sctk::reexports::calloop::channel::{self, Sender};
use sctk::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit as sctk;

/// What a worker delivers to [`App::message`](crate::App::message).
pub type Message = Box<dyn Any + Send>;

enum Envelope {
    Now(Message),
    After(Duration, Message),
    /// The newest message stored under this key is waiting.
    Latest(&'static str),
}

/// Delivered instead of a job's result when the job panicked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobFailed {
    /// The job's (thread's) name.
    pub job: String,
    /// The panic message.
    pub message: String,
}

impl std::fmt::Display for JobFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} failed unexpectedly: {}", self.job, self.message)
    }
}

type Latest = Arc<Mutex<HashMap<&'static str, Message>>>;

/// A handle to the run loop that any thread may use. Cheap to clone.
#[derive(Clone)]
pub struct Waker {
    tx: Sender<Envelope>,
    latest: Latest,
}

impl Waker {
    /// Deliver `msg` to the app on the UI thread. False once the loop has
    /// ended (the worker should stop).
    pub fn send<T: Any + Send>(&self, msg: T) -> bool {
        self.tx.send(Envelope::Now(Box::new(msg))).is_ok()
    }

    /// Deliver `msg` after `delay`. Not cancellable: the app ignores stale
    /// messages (a generation number does it, see Rot Settings' debounce).
    pub fn send_after<T: Any + Send>(&self, delay: Duration, msg: T) -> bool {
        self.tx.send(Envelope::After(delay, Box::new(msg))).is_ok()
    }

    /// Deliver `msg`, replacing a message sent under the same `key` that
    /// the loop has not delivered yet: a fast producer (samples, progress)
    /// never queues more than one message per key.
    pub fn send_latest<T: Any + Send>(&self, key: &'static str, msg: T) -> bool {
        let fresh = match self.latest.lock() {
            Ok(mut m) => m.insert(key, Box::new(msg)).is_none(),
            Err(_) => return false,
        };
        // Only the first message of a burst needs a wakeup.
        !fresh || self.tx.send(Envelope::Latest(key)).is_ok()
    }

    /// Run `job` on a new thread named `name` and deliver its result as a
    /// message; if it panics, a [`JobFailed`] is delivered instead (the
    /// app shows it, nothing hangs waiting for an answer).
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

/// Register the waker's channel on `handle`; `deliver` runs on the loop
/// thread for every message.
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

#[cfg(test)]
mod tests {
    use super::*;
    use sctk::reexports::calloop::EventLoop;
    use std::time::Instant;

    #[test]
    fn worker_messages_wake_the_loop_and_delays_order() {
        let mut l: EventLoop<'static, Vec<i32>> = EventLoop::try_new().unwrap();
        let w = attach(&l.handle(), |got: &mut Vec<i32>, m| {
            got.push(*m.downcast::<i32>().unwrap());
        })
        .unwrap();
        let w2 = w.clone();
        std::thread::spawn(move || {
            assert!(w2.send(1_i32));
        })
        .join()
        .unwrap();
        w.send_after(Duration::from_millis(60), 3_i32);
        w.send_after(Duration::from_millis(10), 2_i32);
        let mut got = Vec::new();
        let end = Instant::now() + Duration::from_secs(5);
        while got.len() < 3 && Instant::now() < end {
            l.dispatch(Duration::from_millis(20), &mut got).unwrap();
        }
        assert_eq!(got, vec![1, 2, 3]);
    }

    #[test]
    fn latest_coalesces_and_jobs_report_panics() {
        let mut l: EventLoop<'static, Vec<String>> = EventLoop::try_new().unwrap();
        let w = attach(&l.handle(), |got: &mut Vec<String>, m| {
            let s = match m.downcast::<i32>() {
                Ok(n) => n.to_string(),
                Err(m) => match m.downcast::<JobFailed>() {
                    Ok(f) => format!("failed {} {}", f.job, f.message),
                    Err(_) => "?".into(),
                },
            };
            got.push(s);
        })
        .unwrap();
        for i in 0..5 {
            w.send_latest("n", i);
        }
        let mut got = Vec::new();
        l.dispatch(Duration::from_millis(50), &mut got).unwrap();
        assert_eq!(got, vec!["4"]);
        got.clear();
        w.spawn_job("ok-job", || 7_i32).unwrap();
        w.spawn_job("bad-job", || -> i32 { panic!("boom") })
            .unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while got.len() < 2 && Instant::now() < end {
            l.dispatch(Duration::from_millis(20), &mut got).unwrap();
        }
        got.sort();
        assert_eq!(got, vec!["7", "failed bad-job boom"]);
    }
}
