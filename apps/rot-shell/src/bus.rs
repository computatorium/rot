use std::future::Future;
use std::thread;

use futures_lite::future;
use rot_desktop::abus::supervise_bus;
use rot_desktop::audio::Reader;
use rot_ui::Waker;

use crate::sys::{self, PROGRAM};
use crate::tray::Tx;
use crate::{Msg, notifyd, polkit, tray};

#[derive(Clone, Copy, Debug, Default)]
pub struct Uses {
    pub battery: bool,
    pub network: bool,
    pub volume: bool,
    pub tray: bool,
}

pub struct Readers {
    pub volume: Option<Reader>,
    pub brightness: Reader,
}

type Svc = Result<(), String>;

async fn when(on: bool, f: impl Future<Output = Svc>) -> Svc {
    if on { f.await } else { future::pending().await }
}

pub fn start(waker: Waker, uses: Uses) -> Readers {
    let vol = uses.volume.then(|| sys::volume_reader(waker.clone()));
    let brightness = sys::brightness_reader(waker.clone());
    let v = vol.clone();
    let spawned = thread::Builder::new()
        .name("rot-shell bus".into())
        .spawn(move || {
            async_io::block_on(async {
                let system = system_bus(&waker, uses);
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
    Readers {
        volume: vol,
        brightness,
    }
}

async fn system_bus(waker: &Waker, uses: Uses) {
    let w = Tx::from(waker);
    let on = waker.clone();
    let agent = waker.clone();
    supervise_bus(
        PROGRAM,
        "system bus",
        true,
        move |b| polkit::setup(b, agent.clone()),
        move |conn| on.send(Msg::System(conn.cloned())),
        |conn| {
            let w = w.clone();
            async move {
                future::try_zip(
                    future::try_zip(
                        when(uses.battery, sys::battery(&conn, &w)),
                        when(uses.network, sys::network(&conn, &w)),
                    ),
                    polkit::serve(&conn),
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
                future::try_zip(
                    future::try_zip(notifyd::serve(&conn), when(uses.tray, tray::run(&conn, &w))),
                    sys::media(&conn, &w),
                )
                .await
                .map(|_| ())
            }
        },
    )
    .await;
}
