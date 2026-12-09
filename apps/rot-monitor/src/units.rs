//! systemd units over D-Bus (org.freedesktop.systemd1) for the system and
//! the user manager, on the one worker thread of this program. The lists
//! follow signals (`Subscribe`, `UnitNew`, `UnitRemoved`, `PropertiesChanged`,
//! `UnitFilesChanged`); nothing polls.

use std::collections::HashMap;

use async_channel::{Receiver, Sender};
use futures_lite::future;
use rot_desktop::abus::{supervise_bus, uncached, watch};
use rot_desktop::backend::Reporter;
use rot_ui::Waker;
use zbus::proxy::MethodFlags;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, MatchRule};

const NAME: &str = "org.freedesktop.systemd1";
const PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub name: String,
    pub description: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    /// `enabled`, `disabled`, `static`, `masked`, ... or empty.
    pub enabled: String,
}

/// How a unit is doing, for colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Failed,
    Running,
    Idle,
    Changing,
    Missing,
}

/// Map the three state strings of systemd to a level.
pub fn level(load: &str, active: &str, sub: &str) -> Level {
    match (load, active, sub) {
        ("not-found" | "error" | "bad-setting", ..) => Level::Missing,
        (_, "failed", _) | (_, _, "failed") => Level::Failed,
        (_, "activating" | "deactivating" | "reloading" | "refreshing", _) => Level::Changing,
        (_, "active", _) => Level::Running,
        _ => Level::Idle,
    }
}

/// The unit file state to show for a unit name: the file's own state, a
/// template instance follows its template, generated units have none.
pub fn enabled_state(name: &str, files: &HashMap<String, String>) -> String {
    if let Some(s) = files.get(name) {
        return s.clone();
    }
    if let Some((tpl, rest)) = name.split_once('@')
        && let Some((_, suffix)) = rest.rsplit_once('.')
        && let Some(s) = files.get(&format!("{tpl}@.{suffix}"))
    {
        return s.clone();
    }
    String::new()
}

/// (path, state) pairs of ListUnitFiles to name → state.
pub fn unit_file_states(files: &[(String, String)]) -> HashMap<String, String> {
    files
        .iter()
        .filter_map(|(p, s)| {
            let base = p.rsplit('/').next()?;
            (!base.is_empty()).then(|| (base.to_string(), s.clone()))
        })
        .collect()
}

/// One row of ListUnits (the fields Monitor shows).
pub type Listed = (String, String, String, String, String);

/// Merge the loaded units with the installed unit files that are not
/// loaded (they are inactive, which is what starting them is for); the
/// result is sorted by name. Template files (`foo@.service`) are not units.
pub fn merge_units(listed: &[Listed], files: &HashMap<String, String>) -> Vec<Unit> {
    let mut out: Vec<Unit> = listed
        .iter()
        .map(|(name, desc, load, active, sub)| Unit {
            name: name.clone(),
            description: desc.clone(),
            load: load.clone(),
            active: active.clone(),
            sub: sub.clone(),
            enabled: enabled_state(name, files),
        })
        .collect();
    let loaded: std::collections::HashSet<&str> = listed.iter().map(|l| l.0.as_str()).collect();
    for (name, state) in files {
        if loaded.contains(name.as_str()) || name.contains("@.") {
            continue;
        }
        out.push(Unit {
            name: name.clone(),
            description: String::new(),
            load: "not-loaded".into(),
            active: "inactive".into(),
            sub: "dead".into(),
            enabled: state.clone(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Unit types the Type filter offers (`None`: all).
pub const TYPES: [(&str, Option<&str>); 6] = [
    ("Services", Some(".service")),
    ("Sockets", Some(".socket")),
    ("Timers", Some(".timer")),
    ("Mounts", Some(".mount")),
    ("Targets", Some(".target")),
    ("All", None),
];

// ── the worker ──────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
    Enable,
    Disable,
}

impl Action {
    pub fn verb(self) -> &'static str {
        match self {
            Action::Start => "start",
            Action::Stop => "stop",
            Action::Restart => "restart",
            Action::Enable => "enable",
            Action::Disable => "disable",
        }
    }
}

/// From the worker to the UI thread.
pub enum Update {
    /// The unit list of one manager; `None`: that manager is not there.
    Units {
        user: bool,
        units: Option<Vec<Unit>>,
    },
    Done {
        name: String,
        action: Action,
        /// On success: a one-line summary of what systemd changed.
        result: Result<String, String>,
    },
}

struct Act {
    name: String,
    action: Action,
}

/// The way to the worker thread; cheap to clone.
#[derive(Clone)]
pub struct Handle {
    system: Sender<Act>,
    user: Sender<Act>,
}

impl Handle {
    pub fn spawn(waker: Waker) -> Option<Handle> {
        let (st, sr) = async_channel::unbounded();
        let (ut, ur) = async_channel::unbounded();
        let started = std::thread::Builder::new()
            .name("rot-monitor bus".into())
            .spawn(move || {
                async_io::block_on(future::zip(
                    bus(true, sr, waker.clone()),
                    bus(false, ur, waker),
                ));
            });
        match started {
            Ok(_) => Some(Handle {
                system: st,
                user: ut,
            }),
            Err(e) => {
                eprintln!("rot-monitor: cannot start the D-Bus worker: {e}");
                None
            }
        }
    }

    pub fn act(&self, user: bool, name: &str, action: Action) {
        let tx = if user { &self.user } else { &self.system };
        let _ = tx.try_send(Act {
            name: name.to_string(),
            action,
        });
    }
}

/// The signals that change the unit list. The names are constants, so a
/// builder error is a programming error reported once, not a crash.
fn rules() -> Vec<MatchRule<'static>> {
    let sig =
        |iface: &'static str, member: &'static str, ns: bool| -> zbus::Result<MatchRule<'static>> {
            let mut b = MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .sender(NAME)?
                .interface(iface)?
                .member(member)?;
            if ns {
                b = b.path_namespace("/org/freedesktop/systemd1/unit")?;
            }
            Ok(b.build())
        };
    [
        sig(MANAGER, "UnitNew", false),
        sig(MANAGER, "UnitRemoved", false),
        sig(MANAGER, "UnitFilesChanged", false),
        sig("org.freedesktop.DBus.Properties", "PropertiesChanged", true),
    ]
    .into_iter()
    .filter_map(|r| {
        r.map_err(|e| eprintln!("rot-monitor: systemd signal rule: {e}"))
            .ok()
    })
    .collect()
}

async fn bus(system: bool, rx: Receiver<Act>, waker: Waker) {
    let label = if system {
        "system manager"
    } else {
        "user manager"
    };
    supervise_bus(
        "rot-monitor",
        label,
        system,
        Ok,
        |_| true,
        |conn| {
            let (rx, waker) = (rx.clone(), waker.clone());
            async move {
                let mut rep = Reporter::new("rot-monitor", label);
                let w = waker.clone();
                let feed = watch(&conn, &mut rep, NAME, rules(), read_units, move |units| {
                    w.send(Update::Units {
                        user: !system,
                        units,
                    })
                });
                future::or(commands(&conn, &rx, &waker), feed).await
            }
        },
    )
    .await;
}

async fn commands(conn: &Connection, rx: &Receiver<Act>, waker: &Waker) -> Result<(), String> {
    while let Ok(a) = rx.recv().await {
        let (c, w) = (conn.clone(), waker.clone());
        conn.executor()
            .spawn(
                async move {
                    let result = act(&c, &a).await;
                    w.send(Update::Done {
                        name: a.name,
                        action: a.action,
                        result,
                    });
                },
                "rot-monitor unit action",
            )
            .detach();
    }
    Ok(())
}

async fn manager(conn: &Connection) -> Result<zbus::Proxy<'static>, String> {
    uncached(conn, NAME, PATH, MANAGER)
        .await
        .map_err(|e| e.to_string())
}

type Row = (
    String,
    String,
    String,
    String,
    String,
    String,
    OwnedObjectPath,
    u32,
    String,
    OwnedObjectPath,
);

async fn read_units(conn: &Connection) -> Result<Vec<Unit>, String> {
    let m = manager(conn).await?;
    // Subscribe makes systemd send the unit signals to this connection; it
    // answers an error when already subscribed, which is fine.
    let _: Result<(), _> = m.call("Subscribe", &()).await;
    let rows: Vec<Row> = m.call("ListUnits", &()).await.map_err(|e| e.to_string())?;
    let files: Vec<(String, String)> = m
        .call("ListUnitFiles", &())
        .await
        .map_err(|e| e.to_string())?;
    let listed: Vec<Listed> = rows
        .into_iter()
        .map(|(n, d, l, a, s, ..)| (n, d, l, a, s))
        .collect();
    Ok(merge_units(&listed, &unit_file_states(&files)))
}

/// Calls ask systemd to allow interactive authorization: polkit shows its
/// own prompt and the call waits for the answer.
async fn act(conn: &Connection, a: &Act) -> Result<String, String> {
    let m = manager(conn).await?;
    let flags = MethodFlags::AllowInteractiveAuth.into();
    let e = |e: zbus::Error| friendly(&e.to_string());
    let mut summary = String::new();
    match a.action {
        Action::Start | Action::Stop | Action::Restart => {
            let method = match a.action {
                Action::Start => "StartUnit",
                Action::Stop => "StopUnit",
                _ => "RestartUnit",
            };
            m.call_with_flags::<_, _, OwnedObjectPath>(
                method,
                flags,
                &(a.name.as_str(), "replace"),
            )
            .await
            .map_err(e)?;
        }
        Action::Enable | Action::Disable => {
            let names = vec![a.name.as_str()];
            // force = false: systemd refuses to replace existing links and
            // reports the conflict instead of overwriting it.
            if a.action == Action::Enable {
                let changes = m
                    .call_with_flags::<_, _, (bool, Vec<(String, String, String)>)>(
                        "EnableUnitFiles",
                        flags,
                        &(names, false, false),
                    )
                    .await
                    .map_err(e)?
                    .map(|(_, c)| c)
                    .unwrap_or_default();
                summary = describe_changes(&changes);
            } else {
                let changes = m
                    .call_with_flags::<_, _, Vec<(String, String, String)>>(
                        "DisableUnitFiles",
                        flags,
                        &(names, false),
                    )
                    .await
                    .map_err(e)?
                    .unwrap_or_default();
                summary = describe_changes(&changes);
            }
            m.call_with_flags::<_, _, ()>("Reload", flags, &())
                .await
                .map_err(e)?;
        }
    }
    Ok(summary)
}

/// The `(type, file, destination)` changes systemd reports for enabling or
/// disabling, as one line.
pub fn describe_changes(changes: &[(String, String, String)]) -> String {
    const SHOWN: usize = 4;
    let mut parts: Vec<String> = changes
        .iter()
        .take(SHOWN)
        .map(|(kind, file, dest)| match kind.as_str() {
            "symlink" => format!("linked {file} -> {dest}"),
            "unlink" => format!("removed {file}"),
            other => format!("{other} {file}"),
        })
        .collect();
    if changes.len() > SHOWN {
        parts.push(format!("and {} more", changes.len() - SHOWN));
    }
    parts.join("; ")
}

fn friendly(raw: &str) -> String {
    if raw.contains("AccessDenied") || raw.contains("Interactive authentication required") {
        "not allowed: authentication was refused or no polkit agent is running".into()
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> HashMap<String, String> {
        unit_file_states(&[
            (
                "/usr/lib/systemd/system/sshd.service".into(),
                "enabled".into(),
            ),
            (
                "/usr/lib/systemd/system/cups.service".into(),
                "disabled".into(),
            ),
            (
                "/usr/lib/systemd/system/getty@.service".into(),
                "enabled".into(),
            ),
            ("/etc/systemd/system/old.service".into(), "masked".into()),
            (
                "/usr/lib/systemd/system/dbus.socket".into(),
                "static".into(),
            ),
        ])
    }

    #[test]
    fn changes_are_described_and_bounded() {
        let c = |k: &str, f: &str, d: &str| (k.to_string(), f.to_string(), d.to_string());
        assert_eq!(describe_changes(&[]), "");
        assert_eq!(
            describe_changes(&[c("symlink", "/etc/a", "/usr/b"), c("unlink", "/etc/c", "")]),
            "linked /etc/a -> /usr/b; removed /etc/c"
        );
        let many: Vec<_> = (0..6).map(|i| c("unlink", &format!("/f{i}"), "")).collect();
        assert!(describe_changes(&many).ends_with("and 2 more"));
    }

    #[test]
    fn state_levels() {
        assert_eq!(level("loaded", "active", "running"), Level::Running);
        assert_eq!(level("loaded", "active", "exited"), Level::Running);
        assert_eq!(level("loaded", "failed", "failed"), Level::Failed);
        assert_eq!(level("loaded", "activating", "start"), Level::Changing);
        assert_eq!(level("loaded", "inactive", "dead"), Level::Idle);
        assert_eq!(level("not-found", "inactive", "dead"), Level::Missing);
        assert_eq!(level("not-loaded", "inactive", "dead"), Level::Idle);
    }

    #[test]
    fn enabled_state_of_files_templates_and_generated_units() {
        let f = files();
        assert_eq!(enabled_state("sshd.service", &f), "enabled");
        assert_eq!(enabled_state("getty@tty1.service", &f), "enabled");
        assert_eq!(enabled_state("-.mount", &f), "");
        assert_eq!(enabled_state("nothing.service", &f), "");
    }

    #[test]
    fn merging_loaded_units_with_unit_files() {
        let listed: Vec<Listed> = vec![
            (
                "sshd.service".into(),
                "OpenSSH Daemon".into(),
                "loaded".into(),
                "active".into(),
                "running".into(),
            ),
            (
                "getty@tty1.service".into(),
                "Getty on tty1".into(),
                "loaded".into(),
                "active".into(),
                "running".into(),
            ),
        ];
        let u = merge_units(&listed, &files());
        let names: Vec<&str> = u.iter().map(|u| u.name.as_str()).collect();
        // cups/old/dbus.socket are installed but not loaded; the template is not a unit.
        assert_eq!(
            names,
            [
                "cups.service",
                "dbus.socket",
                "getty@tty1.service",
                "old.service",
                "sshd.service"
            ]
        );
        let cups = &u[0];
        assert_eq!(
            (
                cups.load.as_str(),
                cups.active.as_str(),
                cups.enabled.as_str()
            ),
            ("not-loaded", "inactive", "disabled")
        );
        assert_eq!(u[4].description, "OpenSSH Daemon");
        assert_eq!(u[4].enabled, "enabled");
        assert_eq!(u[2].enabled, "enabled");
    }

    #[test]
    fn polkit_refusals_are_explained() {
        assert!(friendly("org.freedesktop.DBus.Error.AccessDenied: x").starts_with("not allowed"));
        assert_eq!(friendly("boom"), "boom");
    }
}
