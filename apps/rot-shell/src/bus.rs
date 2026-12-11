use std::future::Future;
use std::sync::{Arc, Mutex};
use std::thread;

use async_channel::{Receiver, Sender};

use futures_lite::future;
use rot_desktop::abus::supervise_bus;
use rot_desktop::audio::Reader;
use rot_ui::Waker;

use crate::sys::{self, PROGRAM};
use crate::tray::Tx;
use crate::{Msg, notifyd, polkit, tray};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Uses {
    pub battery: bool,
    pub network: bool,
    pub bluetooth: bool,
    pub volume: bool,
    pub tray: bool,
}

type Svc = Result<(), String>;

struct Gate<T> {
    state: Arc<Mutex<Option<T>>>,
    wake: Sender<()>,
    woke: Receiver<()>,
}

impl<T> Clone for Gate<T> {
    fn clone(&self) -> Gate<T> {
        Gate {
            state: Arc::clone(&self.state),
            wake: self.wake.clone(),
            woke: self.woke.clone(),
        }
    }
}

impl<T: Clone> Gate<T> {
    fn new(initial: Option<T>) -> Gate<T> {
        let (wake, woke) = async_channel::bounded(1);
        Gate {
            state: Arc::new(Mutex::new(initial)),
            wake,
            woke,
        }
    }

    fn set(&self, value: Option<T>) {
        if let Ok(mut s) = self.state.lock() {
            *s = value;
        }
        let _ = self.wake.try_send(());
    }

    fn current(&self) -> Option<T> {
        while self.woke.try_recv().is_ok() {}
        self.state.lock().ok().and_then(|s| s.clone())
    }

    async fn run<F, Fut>(&self, f: F) -> Svc
    where
        F: Fn(T) -> Fut,
        Fut: Future<Output = Svc>,
    {
        loop {
            let Some(arg) = self.current() else {
                let _ = self.woke.recv().await;
                continue;
            };
            let ran = async { Some(f(arg).await) };
            let changed = async {
                let _ = self.woke.recv().await;
                None
            };
            match future::or(ran, changed).await {
                Some(Err(e)) => return Err(e),
                Some(Ok(())) => {
                    let _ = self.woke.recv().await;
                }
                None => {}
            }
        }
    }
}

#[derive(Clone)]
struct Gates {
    battery: Gate<()>,
    network: Gate<()>,
    bluetooth: Gate<()>,
    tray: Gate<()>,
    volume: Gate<Reader>,
    detail: Gate<sys::Feed>,
    sound: Gate<Reader>,
}

pub struct Bus {
    waker: Waker,
    uses: Uses,
    gates: Gates,
    volume: Option<Reader>,
}

impl Bus {
    pub fn volume(&self) -> Option<Reader> {
        self.volume.clone()
    }

    pub fn set_detail(&self, feed: Option<sys::Feed>) {
        self.gates.detail.set(feed);
    }

    pub fn set_sound(&self, reader: Option<Reader>) {
        self.gates.sound.set(reader);
    }

    pub fn set_uses(&mut self, uses: Uses) {
        if uses == self.uses {
            return;
        }
        let on = |b: bool| b.then_some(());
        if uses.battery != self.uses.battery {
            self.gates.battery.set(on(uses.battery));
        }
        if uses.network != self.uses.network {
            self.gates.network.set(on(uses.network));
        }
        if uses.bluetooth != self.uses.bluetooth {
            self.gates.bluetooth.set(on(uses.bluetooth));
        }
        if uses.tray != self.uses.tray {
            self.gates.tray.set(on(uses.tray));
        }
        if uses.volume != self.uses.volume {
            self.volume = uses.volume.then(|| sys::volume_reader(self.waker.clone()));
            self.gates.volume.set(self.volume.clone());
        }
        self.uses = uses;
    }
}

pub fn start(waker: Waker, uses: Uses) -> (Bus, Reader) {
    let on = |b: bool| b.then_some(());
    let volume = uses.volume.then(|| sys::volume_reader(waker.clone()));
    let brightness = sys::brightness_reader(waker.clone());
    let gates = Gates {
        battery: Gate::new(on(uses.battery)),
        network: Gate::new(on(uses.network)),
        bluetooth: Gate::new(on(uses.bluetooth)),
        tray: Gate::new(on(uses.tray)),
        volume: Gate::new(volume.clone()),
        detail: Gate::new(None),
        sound: Gate::new(None),
    };
    let (g, w) = (gates.clone(), waker.clone());
    let spawned = thread::Builder::new()
        .name("rot-shell bus".into())
        .spawn(move || {
            async_io::block_on(async {
                let system = system_bus(&w, &g);
                let session = session_bus(&w, &g);
                let pactl = async {
                    let _ = g
                        .volume
                        .run(|v| async move {
                            sys::pactl(v).await;
                            Ok(())
                        })
                        .await;
                };
                let sound = async {
                    let _ = g
                        .sound
                        .run(|r| async move {
                            sys::sound_events(r).await;
                            Ok(())
                        })
                        .await;
                };
                future::zip(future::zip(system, session), future::zip(pactl, sound)).await;
            });
        });
    if let Err(e) = spawned {
        eprintln!("rot-shell: cannot start the D-Bus worker: {e}");
    }
    let bus = Bus {
        waker,
        uses,
        gates,
        volume,
    };
    (bus, brightness)
}

async fn system_bus(waker: &Waker, gates: &Gates) {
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
            let (w, gates) = (w.clone(), gates.clone());
            async move {
                future::try_zip(
                    future::try_zip(
                        future::try_zip(
                            gates.battery.run(|()| sys::battery(&conn, &w)),
                            gates.network.run(|()| sys::network(&conn, &w)),
                        ),
                        gates.bluetooth.run(|()| sys::bluetooth(&conn, &w)),
                    ),
                    future::try_zip(
                        polkit::serve(&conn),
                        gates.detail.run(|f| sys::feed(&conn, &w, f)),
                    ),
                )
                .await
                .map(|_| ())
            }
        },
    )
    .await;
}

async fn session_bus(waker: &Waker, gates: &Gates) {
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
            let (w, gates) = (w3.clone(), gates.clone());
            async move {
                future::try_zip(
                    future::try_zip(
                        notifyd::serve(&conn),
                        gates.tray.run(|()| tray::run(&conn, &w)),
                    ),
                    sys::media(&conn, &w),
                )
                .await
                .map(|_| ())
            }
        },
    )
    .await;
}
