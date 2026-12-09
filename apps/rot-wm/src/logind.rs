//! logind on the system bus, on one small worker thread (rot-desktop's
//! `abus`: one connection, no executor threads): a `sleep` delay inhibitor
//! held while `lock_before_sleep` is on, `PrepareForSleep` and the
//! session's `Lock` signal. The worker only forwards; sequencing lives in
//! [`crate::idle::SleepLock`] on the compositor thread, which answers with
//! [`Cmd::Release`].
//!
//! The inhibitor is retaken after resume (`PrepareForSleep(false)`) and
//! after a reconnect. Nothing here runs unless the session is a real DRM
//! session (never nested, never in tests).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_lite::{StreamExt, future};
use rot_desktop::abus;
use smithay::reexports::calloop::channel::Sender;
use tracing::{debug, warn};
use zbus::zvariant::OwnedFd;

const DEST: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";

/// Worker to compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    /// `PrepareForSleep(start)`.
    Sleep(bool),
    /// `loginctl lock-session` (or lock-sessions).
    Lock,
}

/// Compositor to worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// The lock is in place (or gave up): let the system sleep.
    Release,
    /// `lock_before_sleep` changed (the flag is already stored).
    Reconfigure,
}

pub struct Logind {
    tx: async_channel::Sender<Cmd>,
    hold: Arc<AtomicBool>,
}

impl Logind {
    /// Start the worker. `hold`: take the delay inhibitor.
    pub fn start(out: Sender<Msg>, hold: bool) -> Option<Logind> {
        let (tx, rx) = async_channel::bounded(8);
        let hold = Arc::new(AtomicBool::new(hold));
        let flag = hold.clone();
        std::thread::Builder::new()
            .name("rot-logind".into())
            .spawn(move || {
                async_io::block_on(abus::supervise_bus(
                    "rot-wm",
                    "logind",
                    true,
                    Ok,
                    |_| true,
                    |conn| run(conn, rx.clone(), out.clone(), flag.clone()),
                ));
            })
            .map_err(|e| warn!(error = %e, "logind worker"))
            .ok()?;
        Some(Logind { tx, hold })
    }

    pub fn release(&self) {
        let _ = self.tx.try_send(Cmd::Release);
    }

    pub fn set_hold(&self, hold: bool) {
        if self.hold.swap(hold, Ordering::Relaxed) != hold {
            let _ = self.tx.try_send(Cmd::Reconfigure);
        }
    }
}

enum Ev {
    Sleep(bool),
    Lock,
    Cmd(Cmd),
    Gone,
    Stop,
}

async fn take_inhibitor(mgr: &zbus::Proxy<'_>) -> Option<OwnedFd> {
    let r = mgr
        .call_method(
            "Inhibit",
            &("sleep", "Rot", "Lock the screen before sleeping", "delay"),
        )
        .await;
    match r.and_then(|m| m.body().deserialize::<OwnedFd>()) {
        Ok(fd) => Some(fd),
        Err(e) => {
            warn!(error = %e, "logind: cannot take the sleep inhibitor");
            None
        }
    }
}

async fn run(
    conn: zbus::Connection,
    rx: async_channel::Receiver<Cmd>,
    out: Sender<Msg>,
    hold: Arc<AtomicBool>,
) -> Result<(), String> {
    let e = |e: zbus::Error| format!("logind: {e}");
    let mgr = abus::uncached(&conn, DEST, MANAGER_PATH, MANAGER)
        .await
        .map_err(e)?;
    let mut sleep = mgr.receive_signal("PrepareForSleep").await.map_err(e)?;
    // This process's own session; `Lock` is emitted on its object.
    let path: zbus::zvariant::OwnedObjectPath = mgr
        .call("GetSessionByPID", &(std::process::id(),))
        .await
        .map_err(e)?;
    let session = abus::uncached(&conn, DEST, path.as_str(), SESSION)
        .await
        .map_err(e)?;
    let mut lock = session.receive_signal("Lock").await.map_err(e)?;

    let mut fd: Option<OwnedFd> = None;
    let mut sleeping = false;
    loop {
        // Held exactly while wanted and the system is not going to sleep.
        if hold.load(Ordering::Relaxed) && fd.is_none() && !sleeping {
            fd = take_inhibitor(&mgr).await;
        } else if !hold.load(Ordering::Relaxed) {
            fd = None;
        }
        let ev = future::or(
            async {
                match sleep.next().await {
                    Some(m) => Ev::Sleep(m.body().deserialize::<bool>().unwrap_or(false)),
                    None => Ev::Gone,
                }
            },
            future::or(
                async {
                    match lock.next().await {
                        Some(_) => Ev::Lock,
                        None => Ev::Gone,
                    }
                },
                async {
                    match rx.recv().await {
                        Ok(c) => Ev::Cmd(c),
                        Err(_) => Ev::Stop,
                    }
                },
            ),
        )
        .await;
        match ev {
            Ev::Sleep(start) => {
                sleeping = start;
                debug!(start, "logind: PrepareForSleep");
                if out.send(Msg::Sleep(start)).is_err() {
                    return Ok(());
                }
            }
            Ev::Lock => {
                if out.send(Msg::Lock).is_err() {
                    return Ok(());
                }
            }
            Ev::Cmd(Cmd::Release) => fd = None,
            Ev::Cmd(Cmd::Reconfigure) => {}
            Ev::Stop => return Ok(()),
            Ev::Gone => return Err("D-Bus connection closed".into()),
        }
    }
}
