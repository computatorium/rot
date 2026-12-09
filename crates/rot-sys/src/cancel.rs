//! Cooperative cancellation shared by the CLI and the installer worker.
//!
//! A [`CancelToken`] is a flag plus the process groups of running children.
//! Cancelling sets the flag and sends SIGTERM to every registered group, so a
//! long `pacstrap` or `mkinitcpio` run stops promptly without polling.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }

    /// Request cancellation: SIGTERM to registered child process groups,
    /// followed by SIGKILL after a grace period if they are still alive.
    pub fn cancel(&self) {
        if self.inner.cancelled.swap(true, Ordering::SeqCst) {
            return;
        }
        let groups: Vec<i32> = self.groups();
        for &pgid in &groups {
            signal_group(pgid, libc::SIGTERM);
        }
        if !groups.is_empty() {
            let token = self.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(10));
                for pgid in token.groups() {
                    signal_group(pgid, libc::SIGKILL);
                }
            });
        }
    }

    /// Clear the flag so the next operation can run (e.g. after the user
    /// chose "retry" in the installer).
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
    }

    fn groups(&self) -> Vec<i32> {
        self.inner
            .groups
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Install SIGINT/SIGTERM/SIGHUP handling that cancels this token.
    /// Used by the CLI; the TUI receives Ctrl-C as a key event instead.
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
        // SAFETY: kill(2) with a negative pid targets a process group; errors
        // (group already gone) are harmless and ignored.
        unsafe {
            libc::kill(-pgid, sig);
        }
    }
}
