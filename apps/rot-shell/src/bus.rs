//! The one worker thread of rot-shell's D-Bus and `pactl` work.
//!
//! One system-bus connection (UPower, NetworkManager) and one session-bus
//! connection (the Notifications server, the tray watcher and host) are
//! built without executor threads and driven from here, together with the
//! `pactl subscribe` reader, by a single `async_io::block_on`. Each
//! backend keeps its own recovery (backoff, `NameOwnerChanged`, one log
//! line per change); a lost bus connection is rebuilt with backoff and
//! every service on it starts again.

use std::future::Future;
use std::thread;

use futures_lite::future;
use rot_desktop::abus::supervise_bus;
use rot_desktop::audio::Reader;
use rot_ui::Waker;

use crate::sys::{self, PROGRAM};
use crate::tray::Tx;
use crate::{Msg, notifyd, tray};

/// Which backends the configured bar needs.
#[derive(Clone, Copy, Debug, Default)]
pub struct Uses {
    pub battery: bool,
    pub network: bool,
    pub volume: bool,
    pub tray: bool,
}

type Svc = Result<(), String>;

/// Run `f` when `on`, otherwise stay out of the way (never finishes, so a
/// `try_zip` with it keeps the other side).
async fn when(on: bool, f: impl Future<Output = Svc>) -> Svc {
    if on { f.await } else { future::pending().await }
}

/// Start the worker. Returns the volume reader (to refresh after the UI
/// changed the volume itself) when the volume module is in use.
pub fn start(waker: Waker, uses: Uses) -> Option<Reader> {
    let vol = uses.volume.then(|| sys::volume_reader(waker.clone()));
    let v = vol.clone();
    let spawned = thread::Builder::new()
        .name("rot-shell bus".into())
        .spawn(move || {
            async_io::block_on(async {
                let system = async {
                    if uses.battery || uses.network {
                        system_bus(&waker, uses).await;
                    }
                };
                let session = async {
                    session_bus(&waker, uses).await;
                };
                let pactl = async {
                    if let Some(v) = v {
                        sys::pactl(v).await;
                    }
                };
                future::zip(future::zip(system, session), pactl).await;
            });
        });
    if let Err(e) = spawned {
        eprintln!("rot-shell: cannot start the D-Bus worker: {e}");
    }
    vol
}

async fn system_bus(waker: &Waker, uses: Uses) {
    let w = Tx::from(waker);
    supervise_bus(
        PROGRAM,
        "system bus",
        true,
        Ok,
        |_| true,
        |conn| {
            let w = w.clone();
            async move {
                // Both modules end only when the connection or the UI is
                // gone; either ending the other with it is right.
                future::try_zip(
                    when(uses.battery, sys::battery(&conn, &w)),
                    when(uses.network, sys::network(&conn, &w)),
                )
                .await
                .map(|_| ())
            }
        },
    )
    .await;
}

async fn session_bus(waker: &Waker, uses: Uses) {
    let w = waker.clone();
    let w2 = waker.clone();
    let w3 = Tx::from(waker);
    supervise_bus(
        PROGRAM,
        "session bus",
        false,
        move |b| notifyd::setup(b, w.clone()),
        move |conn| w2.send(Msg::Session(conn.cloned())),
        move |conn| {
            let w = w3.clone();
            async move {
                future::try_zip(notifyd::serve(&conn), when(uses.tray, tray::run(&conn, &w)))
                    .await
                    .map(|_| ())
            }
        },
    )
    .await;
}
