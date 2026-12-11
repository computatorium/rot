use std::collections::HashMap;
use std::pin::Pin;

use futures_lite::{Stream, StreamExt};
use zbus::Connection;
use zbus::zvariant::Value;

use crate::abus::uncached;

pub const LOGIND: &str = "org.freedesktop.login1";
pub const MANAGER_PATH: &str = "/org/freedesktop/login1";
pub const SESSION_PATH: &str = "/org/freedesktop/login1/session/auto";
pub const I_MANAGER: &str = "org.freedesktop.login1.Manager";
pub const I_SESSION: &str = "org.freedesktop.login1.Session";
const I_PROPERTIES: &str = "org.freedesktop.DBus.Properties";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    Sleep(bool),
    Lock,
    Unlock,
    LockedHint(bool),
}

pub type EventStream = Pin<Box<dyn Stream<Item = SessionEvent> + Send>>;

pub async fn locked_hint(conn: &Connection) -> zbus::Result<bool> {
    uncached(conn, LOGIND, SESSION_PATH, I_SESSION)
        .await?
        .get_property("LockedHint")
        .await
}

pub async fn id(conn: &Connection) -> zbus::Result<String> {
    uncached(conn, LOGIND, SESSION_PATH, I_SESSION)
        .await?
        .get_property("Id")
        .await
}

pub async fn set_locked_hint(conn: &Connection, locked: bool) -> zbus::Result<()> {
    uncached(conn, LOGIND, SESSION_PATH, I_SESSION)
        .await?
        .call_method("SetLockedHint", &(locked,))
        .await
        .map(|_| ())
}

type Changed<'a> = (String, HashMap<String, Value<'a>>, Vec<String>);

pub async fn events(conn: &Connection) -> zbus::Result<EventStream> {
    let mgr = uncached(conn, LOGIND, MANAGER_PATH, I_MANAGER).await?;
    let session = uncached(conn, LOGIND, SESSION_PATH, I_SESSION).await?;
    let props = uncached(conn, LOGIND, SESSION_PATH, I_PROPERTIES).await?;

    let sleep = mgr
        .receive_signal("PrepareForSleep")
        .await?
        .filter_map(|m| m.body().deserialize::<bool>().ok().map(SessionEvent::Sleep));
    let lock = session
        .receive_signal("Lock")
        .await?
        .map(|_| SessionEvent::Lock);
    let unlock = session
        .receive_signal("Unlock")
        .await?
        .map(|_| SessionEvent::Unlock);
    let hint = props
        .receive_signal("PropertiesChanged")
        .await?
        .filter_map(|m| {
            let body = m.body();
            let (iface, changed, _): Changed<'_> = body.deserialize().ok()?;
            if iface != I_SESSION {
                return None;
            }
            match changed.get("LockedHint")? {
                Value::Bool(b) => Some(SessionEvent::LockedHint(*b)),
                _ => None,
            }
        });
    Ok(Box::pin(sleep.race(lock).race(unlock).race(hint)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    Lock,
    Suspend,
    Logout,
    Reboot,
    Poweroff,
}

#[derive(Debug, thiserror::Error)]
pub enum LeaveError {
    #[error("{0}")]
    Wm(#[from] crate::wm::Error),
    #[error("could not {what}: {why}")]
    Logind { what: &'static str, why: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocker {
    pub who: String,
    pub why: String,
    pub hard: bool,
}

const MAX_BLOCKERS: usize = 16;
const MAX_TEXT: usize = 120;

fn short(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TEXT)
        .collect()
}

impl Leave {
    pub const ALL: [Leave; 5] = [
        Leave::Lock,
        Leave::Suspend,
        Leave::Logout,
        Leave::Reboot,
        Leave::Poweroff,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Leave::Lock => "Lock",
            Leave::Suspend => "Sleep",
            Leave::Logout => "Log out",
            Leave::Reboot => "Restart",
            Leave::Poweroff => "Shut down",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Leave::Lock => "system-lock-screen-symbolic",
            Leave::Suspend => "weather-clear-night-symbolic",
            Leave::Logout => "system-log-out-symbolic",
            Leave::Reboot => "system-reboot-symbolic",
            Leave::Poweroff => "system-shutdown-symbolic",
        }
    }

    pub fn loses_work(self) -> bool {
        matches!(self, Leave::Logout | Leave::Reboot | Leave::Poweroff)
    }

    fn inhibited_by(self) -> Option<&'static str> {
        match self {
            Leave::Suspend => Some("sleep"),
            Leave::Reboot | Leave::Poweroff => Some("shutdown"),
            Leave::Lock | Leave::Logout => None,
        }
    }

    pub fn blockers(self) -> Vec<Blocker> {
        let Some(what) = self.inhibited_by() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if what == "shutdown" && std::path::Path::new(rot_core::pacman::DB_LOCK).exists() {
            out.push(Blocker {
                who: "Package update".into(),
                why: "pacman is changing the system; stopping now can leave it unbootable".into(),
                hard: true,
            });
        }
        let listed = crate::abus::block_on_bus(true, async |conn| {
            uncached(conn, LOGIND, MANAGER_PATH, I_MANAGER)
                .await
                .map_err(|e| e.to_string())?
                .call::<_, _, Vec<(String, String, String, String, u32, u32)>>(
                    "ListInhibitors",
                    &(),
                )
                .await
                .map_err(|e| e.to_string())
        })
        .unwrap_or_default();
        out.extend(
            listed
                .into_iter()
                .filter(|(w, _, _, mode, _, _)| mode == "block" && w.split(':').any(|x| x == what))
                .take(MAX_BLOCKERS)
                .map(|(_, who, why, _, _, _)| Blocker {
                    who: short(&who),
                    why: short(&why),
                    hard: false,
                }),
        );
        out
    }

    fn logind(self) -> Option<(&'static str, &'static str)> {
        match self {
            Leave::Suspend => Some(("Suspend", "suspend")),
            Leave::Reboot => Some(("Reboot", "restart")),
            Leave::Poweroff => Some(("PowerOff", "shut down")),
            Leave::Lock | Leave::Logout => None,
        }
    }

    pub fn run(self) -> Result<(), LeaveError> {
        match (self, self.logind()) {
            (_, Some((method, what))) => crate::abus::block_on_bus(true, async |conn| {
                uncached(conn, LOGIND, MANAGER_PATH, I_MANAGER)
                    .await
                    .map_err(|e| e.to_string())?
                    .call_method(method, &(true,))
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
            .map_err(|why| LeaveError::Logind { what, why }),
            (Leave::Logout, None) => {
                crate::abus::block_on_bus(true, async |conn| terminate_own(conn).await).map_err(
                    |why| LeaveError::Logind {
                        what: "log out",
                        why,
                    },
                )
            }
            (_, None) => crate::wm::action("lock").map(|_| ()).map_err(Into::into),
        }
    }
}

async fn terminate_own(conn: &Connection) -> Result<(), String> {
    let e = |e: zbus::Error| e.to_string();
    let manager = uncached(conn, LOGIND, MANAGER_PATH, I_MANAGER)
        .await
        .map_err(e)?;
    let user: zbus::zvariant::OwnedObjectPath = manager
        .call("GetUser", &(rot_sys::user::uid(),))
        .await
        .map_err(e)?;
    let (_, session): (String, zbus::zvariant::OwnedObjectPath) =
        uncached(conn, LOGIND, user.as_str(), "org.freedesktop.login1.User")
            .await
            .map_err(e)?
            .get_property("Display")
            .await
            .map_err(e)?;
    if session.as_str() == "/" {
        return Err("logind knows no graphical session of this user".into());
    }
    uncached(conn, LOGIND, session.as_str(), I_SESSION)
        .await
        .map_err(e)?
        .call_method("Terminate", &())
        .await
        .map(|_| ())
        .map_err(e)
}
