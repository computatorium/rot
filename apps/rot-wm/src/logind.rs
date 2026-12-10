use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_lite::{StreamExt, future};
use rot_desktop::abus;
use rot_desktop::session::{self, SessionEvent};
use rot_desktop::upower;
use smithay::reexports::calloop::channel::Sender;
use tracing::{debug, info, warn};
use zbus::zvariant::OwnedFd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    Sleep(bool),

    Lock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Release,

    Reconfigure,

    LockedHint,

    Suspend { idle: u64, battery: u32, ac: u32 },
}

pub struct Logind {
    tx: async_channel::Sender<Cmd>,
    hold: Arc<AtomicBool>,
    locked: Arc<AtomicBool>,
}

impl Logind {
    pub fn start(out: Sender<Msg>, hold: bool) -> Option<Logind> {
        let (tx, rx) = async_channel::bounded(8);
        let hold = Arc::new(AtomicBool::new(hold));
        let flag = hold.clone();
        let locked = Arc::new(AtomicBool::new(false));
        let hint = locked.clone();
        std::thread::Builder::new()
            .name("rot-logind".into())
            .spawn(move || {
                async_io::block_on(abus::supervise_bus(
                    "rot-wm",
                    "logind",
                    true,
                    Ok,
                    |_| true,
                    |conn| run(conn, rx.clone(), out.clone(), flag.clone(), hint.clone()),
                ));
            })
            .map_err(|e| warn!(error = %e, "logind worker"))
            .ok()?;
        Some(Logind { tx, hold, locked })
    }

    pub fn release(&self) {
        let _ = self.tx.try_send(Cmd::Release);
    }

    pub fn suspend_if_due(&self, idle: u64, battery: u32, ac: u32) {
        let _ = self.tx.try_send(Cmd::Suspend { idle, battery, ac });
    }

    pub fn set_hold(&self, hold: bool) {
        if self.hold.swap(hold, Ordering::Relaxed) != hold {
            let _ = self.tx.try_send(Cmd::Reconfigure);
        }
    }

    pub fn set_locked(&self, locked: bool) {
        if self.locked.swap(locked, Ordering::Relaxed) != locked {
            let _ = self.tx.try_send(Cmd::LockedHint);
        }
    }
}

enum Ev {
    Session(SessionEvent),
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
    locked: Arc<AtomicBool>,
) -> Result<(), String> {
    let e = |e: zbus::Error| format!("logind: {e}");
    let mgr = abus::uncached(
        &conn,
        session::LOGIND,
        session::MANAGER_PATH,
        session::I_MANAGER,
    )
    .await
    .map_err(e)?;
    let mut events = session::events(&conn).await.map_err(e)?;
    session::set_locked_hint(&conn, locked.load(Ordering::Relaxed))
        .await
        .map_err(e)?;

    let mut fd: Option<OwnedFd> = None;
    let mut sleeping = false;
    loop {
        if hold.load(Ordering::Relaxed) && fd.is_none() && !sleeping {
            fd = take_inhibitor(&mgr).await;
        } else if !hold.load(Ordering::Relaxed) {
            fd = None;
        }
        let ev = future::or(
            async {
                match events.next().await {
                    Some(m) => Ev::Session(m),
                    None => Ev::Gone,
                }
            },
            async {
                match rx.recv().await {
                    Ok(c) => Ev::Cmd(c),
                    Err(_) => Ev::Stop,
                }
            },
        )
        .await;
        match ev {
            Ev::Session(SessionEvent::Sleep(start)) => {
                sleeping = start;
                debug!(start, "logind: PrepareForSleep");
                if out.send(Msg::Sleep(start)).is_err() {
                    return Ok(());
                }
            }
            Ev::Session(SessionEvent::Lock) => {
                if out.send(Msg::Lock).is_err() {
                    return Ok(());
                }
            }
            Ev::Session(SessionEvent::Unlock | SessionEvent::LockedHint(_)) => {}
            Ev::Cmd(Cmd::LockedHint) => {
                session::set_locked_hint(&conn, locked.load(Ordering::Relaxed))
                    .await
                    .map_err(e)?;
            }
            Ev::Cmd(Cmd::Suspend { idle, battery, ac }) => {
                let on_battery = upower::read(&conn)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|b| b.state.on_battery());
                let limit = if on_battery { battery } else { ac };
                if limit != 0 && idle >= u64::from(limit) {
                    info!(idle, on_battery, "logind: suspending an idle machine");
                    if let Err(err) = mgr.call_method("Suspend", &(false,)).await {
                        warn!(error = %err, "logind: Suspend refused");
                    }
                }
            }
            Ev::Cmd(Cmd::Release) => fd = None,
            Ev::Cmd(Cmd::Reconfigure) => {}
            Ev::Stop => return Ok(()),
            Ev::Gone => return Err("D-Bus connection closed".into()),
        }
    }
}
