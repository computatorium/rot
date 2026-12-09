//! Delivering work to the UI thread from anywhere.
//!
//! [`run`](crate::run) hands the app a [`Waker`] in [`App::start`]
//! (crate::App::start). Worker threads (and the app itself) call
//! [`Waker::send`]; the loop wakes, calls [`App::message`](crate::App::message)
//! on the UI thread and repaints. [`Waker::send_after`] delivers after a
//! delay with a calloop timer (debouncing, timeouts).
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
//!             let out = std::process::Command::new("uname").output();
//!             waker.send(Done(
//!                 out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
//!                     .map_err(|e| e.to_string()),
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
}

/// A handle to the run loop that any thread may use. Cheap to clone.
#[derive(Clone)]
pub struct Waker {
    tx: Sender<Envelope>,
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
}

/// Register the waker's channel on `handle`; `deliver` runs on the loop
/// thread for every message.
pub(crate) fn attach<D: 'static>(
    handle: &LoopHandle<'static, D>,
    deliver: impl Fn(&mut D, Message) + Clone + 'static,
) -> Result<Waker, String> {
    let (tx, rx) = channel::channel::<Envelope>();
    let h = handle.clone();
    handle
        .insert_source(rx, move |ev, _, d| {
            let channel::Event::Msg(env) = ev else { return };
            match env {
                Envelope::Now(m) => deliver(d, m),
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
    Ok(Waker { tx })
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
}
