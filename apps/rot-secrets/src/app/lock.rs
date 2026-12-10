use std::time::Duration;

use futures_lite::StreamExt;
use rot_desktop::abus;
use rot_desktop::session::{self, SessionEvent};
use rot_ui::{Ui, Waker};

use super::vault_page::Phase;
use super::{Local, Secrets};

pub const IDLE_TICK: Duration = Duration::from_secs(15);

pub fn watch(waker: &Waker) {
    let waker = waker.clone();
    let spawned = std::thread::Builder::new()
        .name("secrets-session".into())
        .spawn(move || {
            async_io::block_on(abus::supervise_bus(
                "rot-secrets",
                "login session",
                true,
                Ok,
                |_| true,
                move |conn| {
                    let waker = waker.clone();
                    async move {
                        let mut events = session::events(&conn).await.map_err(|e| e.to_string())?;
                        while let Some(event) = events.next().await {
                            if !waker.send(Local::Session(event)) {
                                return Ok(());
                            }
                        }
                        Err("the login session signal stream ended".to_string())
                    }
                },
            ));
        });
    drop(spawned);
}

impl Secrets {
    pub(crate) fn idle_check(&mut self, ui: &mut Ui) {
        let minutes = u64::from(self.config.lock.idle_minutes);
        if minutes > 0
            && self.vault.phase == Phase::Open
            && self.activity.elapsed() >= Duration::from_secs(minutes * 60)
        {
            self.vault_lock(ui, "Locked after being idle.");
        }
        if let Some(w) = &self.waker {
            w.send_after(IDLE_TICK, Local::Idle);
        }
    }

    pub(crate) fn session_event(&mut self, ui: &mut Ui, event: SessionEvent) {
        let lock = &self.config.lock;
        let (why, wanted) = match event {
            SessionEvent::Sleep(true) => ("Locked before sleep.", lock.on_suspend),
            SessionEvent::Lock | SessionEvent::LockedHint(true) => {
                ("Locked with the screen.", lock.on_screen_lock)
            }
            SessionEvent::Sleep(false) | SessionEvent::Unlock | SessionEvent::LockedHint(false) => {
                return;
            }
        };
        if wanted {
            self.vault_lock(ui, why);
        }
    }
}
