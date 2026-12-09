//! The one worker thread of Settings' D-Bus work.
//!
//! One system-bus connection (NetworkManager, power-profiles-daemon,
//! UPower, BlueZ and the Bluetooth pairing agent) is built without an
//! executor thread and driven from here by a single `async_io::block_on`.
//! The thread starts when the first page that needs it opens; each page's
//! feed starts when that page is first shown ([`Handle::start`]); actions
//! run as tasks on the connection's executor and report through the
//! `Waker`. A lost connection is rebuilt with backoff and every started
//! feed begins again (`abus::supervise_bus`).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::thread;

use async_channel::{Receiver, Sender};
use futures_lite::future;
use rot_desktop::abus::supervise_bus;
use rot_sys::secret::Secret;
use rot_ui::Waker;
use zbus::Connection;

use super::bluez::{self, Agent, Answer, Shared};
use super::{nm, power, users};
use crate::live::{Op, Update};

/// A feed that runs while its page is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Svc {
    Net,
    Power,
    Bluetooth,
    /// Whether AccountsService is there.
    Users,
}

enum Cmd {
    Start(Svc),
    Act { op: Op, secret: Option<Secret> },
    Answer { id: u64, answer: Answer },
}

/// The way to the worker; cheap to clone.
#[derive(Clone)]
pub struct Handle {
    tx: Sender<Cmd>,
}

impl Handle {
    /// Start the worker. `None` when the thread cannot be created.
    pub fn spawn(waker: Waker) -> Option<Handle> {
        let (tx, rx) = async_channel::unbounded();
        let w = waker.clone();
        let agent = Shared::new(Box::new(move |e| w.send(Update::BtAgent(e))));
        let started = thread::Builder::new()
            .name("rot-settings bus".into())
            .spawn(move || async_io::block_on(run(rx, waker, agent)));
        match started {
            Ok(_) => Some(Handle { tx }),
            Err(e) => {
                eprintln!("rot-settings: cannot start the D-Bus worker: {e}");
                None
            }
        }
    }

    /// Run `svc`'s feed (and keep it running).
    pub fn start(&self, svc: Svc) {
        let _ = self.tx.try_send(Cmd::Start(svc));
    }

    /// Run an action; its result arrives as [`Update::Done`].
    pub fn act(&self, op: Op, secret: Option<Secret>) {
        let _ = self.tx.try_send(Cmd::Act { op, secret });
    }

    /// The user's answer to a pairing request.
    pub fn answer(&self, id: u64, answer: Answer) {
        let _ = self.tx.try_send(Cmd::Answer { id, answer });
    }
}

/// Opens once, then stays open (also across reconnects).
struct Gate {
    open: Cell<bool>,
    tx: Sender<()>,
    rx: Receiver<()>,
}

impl Gate {
    fn new() -> Gate {
        let (tx, rx) = async_channel::bounded(1);
        Gate {
            open: Cell::new(false),
            tx,
            rx,
        }
    }

    fn open(&self) {
        self.open.set(true);
        let _ = self.tx.try_send(());
    }

    async fn run(&self, f: impl Future<Output = Result<(), String>>) -> Result<(), String> {
        while !self.open.get() {
            let _ = self.rx.recv().await;
        }
        f.await
    }
}

struct Gates {
    net: Gate,
    power: Gate,
    bt: Gate,
    users: Gate,
}

impl Gates {
    fn get(&self, s: Svc) -> &Gate {
        match s {
            Svc::Net => &self.net,
            Svc::Power => &self.power,
            Svc::Bluetooth => &self.bt,
            Svc::Users => &self.users,
        }
    }
}

async fn run(rx: Receiver<Cmd>, waker: Waker, agent: Arc<Shared>) {
    let gates = Rc::new(Gates {
        net: Gate::new(),
        power: Gate::new(),
        bt: Gate::new(),
        users: Gate::new(),
    });
    let served = agent.clone();
    supervise_bus(
        "rot-settings",
        "system bus",
        true,
        move |b| b.serve_at(bluez::AGENT_PATH, Agent(served.clone())),
        |_| true,
        |conn| {
            let (gates, rx, waker, agent) =
                (gates.clone(), rx.clone(), waker.clone(), agent.clone());
            async move {
                let feeds = async {
                    future::try_zip(
                        future::try_zip(
                            future::try_zip(
                                gates.net.run(nm::service(&conn, &waker)),
                                gates.power.run(power::service(&conn, &waker)),
                            ),
                            gates.bt.run(bluez::service(&conn, &waker)),
                        ),
                        gates.users.run(users::service(&conn, &waker)),
                    )
                    .await
                    .map(|_| ())
                };
                // The command loop ends with the UI; so does the worker.
                future::or(commands(&conn, &rx, &waker, &agent, &gates), feeds).await
            }
        },
    )
    .await;
}

async fn commands(
    conn: &Connection,
    rx: &Receiver<Cmd>,
    waker: &Waker,
    agent: &Shared,
    gates: &Gates,
) -> Result<(), String> {
    while let Ok(cmd) = rx.recv().await {
        match cmd {
            Cmd::Start(s) => gates.get(s).open(),
            Cmd::Answer { id, answer } => {
                agent.answer(id, answer);
            }
            Cmd::Act { op, secret } => {
                let (c, w) = (conn.clone(), waker.clone());
                conn.executor()
                    .spawn(
                        async move {
                            let result = act(&c, &op, secret.as_ref()).await;
                            w.send(Update::Done { op, result });
                        },
                        "rot-settings action",
                    )
                    .detach();
            }
        }
    }
    Ok(())
}

async fn act(conn: &Connection, op: &Op, secret: Option<&Secret>) -> Result<(), String> {
    if op.is_bluetooth() {
        bluez::act(conn, op).await
    } else if op.is_accounts() {
        users::act(conn, op).await
    } else if matches!(op, Op::Profile(_)) {
        power::act(conn, op).await
    } else {
        nm::act(conn, op, secret).await
    }
}
