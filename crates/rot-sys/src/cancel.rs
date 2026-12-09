#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Clone, Default)]
pub struct CancelToken {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    cancelled: AtomicBool,
    groups: Mutex<Vec<i32>>,

    groups_changed: Condvar,

    cancel_signal: (Mutex<()>, Condvar),
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) {
        if self.inner.cancelled.swap(true, Ordering::SeqCst) {
            return;
        }
        drop(self.inner.cancel_signal.0.lock());
        self.inner.cancel_signal.1.notify_all();
        let groups: Vec<i32> = self.groups();
        for &pgid in &groups {
            signal_group(pgid, libc::SIGTERM);
        }
        if !groups.is_empty() {
            let token = self.clone();
            thread::spawn(move || token.kill_after(Duration::from_secs(10)));
        }
    }

    pub fn wait_timeout(&self, timeout: Duration) -> bool {
        let (lock, cv) = &self.inner.cancel_signal;
        let Ok(guard) = lock.lock() else {
            return self.is_cancelled();
        };
        let _ = cv.wait_timeout_while(guard, timeout, |_| !self.is_cancelled());
        self.is_cancelled()
    }

    pub fn reset(&self) {
        self.inner.cancelled.store(false, Ordering::SeqCst);
    }

    pub(crate) fn register_group(&self, pgid: i32) {
        if let Ok(mut g) = self.inner.groups.lock() {
            g.push(pgid);
        }
        if self.is_cancelled() {
            signal_group(pgid, libc::SIGTERM);
        }
    }

    pub(crate) fn unregister_group(&self, pgid: i32) {
        if let Ok(mut g) = self.inner.groups.lock() {
            g.retain(|&p| p != pgid);
        }
        self.inner.groups_changed.notify_all();
    }

    fn kill_after(&self, grace: Duration) {
        let Ok(guard) = self.inner.groups.lock() else {
            return;
        };
        let Ok((left, _)) = self
            .inner
            .groups_changed
            .wait_timeout_while(guard, grace, |g| !g.is_empty())
        else {
            return;
        };
        for &pgid in left.iter() {
            signal_group(pgid, libc::SIGKILL);
        }
    }

    fn groups(&self) -> Vec<i32> {
        self.inner
            .groups
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn install_signal_handler(&self) -> anyhow::Result<()> {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP])?;
        let token = self.clone();
        thread::Builder::new()
            .name("rot-signals".into())
            .spawn(move || {
                for _ in signals.forever() {
                    token.cancel();
                }
            })?;
        Ok(())
    }
}

fn signal_group(pgid: i32, sig: i32) {
    if pgid > 1 {
        unsafe {
            libc::kill(-pgid, sig);
        }
    }
}
