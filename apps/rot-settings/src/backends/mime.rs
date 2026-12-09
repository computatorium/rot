//! Default applications: per role the default and the candidates for its
//! first type from rot-desktop (`mimeapps.list` per the XDG specification,
//! desktop entries declaring the type or a parent of it); setting one
//! writes the user's `mimeapps.list` for every type of the role. The
//! Terminal role has no MIME type: it is `rot.toml [desktop] terminal`,
//! offered among the entries in the `TerminalEmulator` category.

use rot_desktop::Entry;
use rot_desktop::mime::{self, Associations, MimeDb};

use crate::live::Op;
use crate::store::{self, Env, Target};

pub struct Role {
    pub id: &'static str,
    pub label: &'static str,
    /// The first type picks the candidates and reads the current default;
    /// setting the default sets every type. Empty for the Terminal role.
    pub mimes: &'static [&'static str],
}

/// The role that is `rot.toml [desktop] terminal`.
pub const TERMINAL: &str = "terminal";
/// Its key in `rot.toml`.
pub const TERMINAL_KEY: &str = "desktop.terminal";

pub const ROLES: &[Role] = &[
    Role {
        id: "browser",
        label: "Web browser",
        mimes: &[
            "x-scheme-handler/http",
            "x-scheme-handler/https",
            "text/html",
        ],
    },
    Role {
        id: "mail",
        label: "Mail",
        mimes: &["x-scheme-handler/mailto"],
    },
    Role {
        id: "files",
        label: "File manager",
        mimes: &["inode/directory"],
    },
    Role {
        id: "editor",
        label: "Text editor",
        mimes: &["text/plain"],
    },
    Role {
        id: "images",
        label: "Image viewer",
        mimes: &[
            "image/png",
            "image/jpeg",
            "image/gif",
            "image/webp",
            "image/svg+xml",
        ],
    },
    Role {
        id: "video",
        label: "Video player",
        mimes: &["video/mp4", "video/x-matroska", "video/webm", "video/mpeg"],
    },
    Role {
        id: "music",
        label: "Music player",
        mimes: &["audio/mpeg", "audio/flac", "audio/ogg", "audio/x-wav"],
    },
    Role {
        id: "pdf",
        label: "PDF viewer",
        mimes: &["application/pdf"],
    },
    Role {
        id: TERMINAL,
        label: "Terminal",
        mimes: &[],
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleView {
    /// Index into [`ROLES`].
    pub role: usize,
    /// Desktop file id of the current default (for the Terminal role the
    /// setting, which may also be a command).
    pub current: Option<String>,
    /// (desktop file id, name), best first.
    pub candidates: Vec<(String, String)>,
    /// Why this role's default could not be read; the other roles are
    /// unaffected.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MimeState {
    pub roles: Vec<RoleView>,
}

/// The options of a role's combo box and the selected one. A current
/// default that no entry lists (uninstalled, hidden, or a command) is
/// still shown, so the combo never claims something else is the default.
pub fn choices(view: &RoleView) -> (Vec<(String, String)>, Option<usize>) {
    let mut opts = view.candidates.clone();
    let sel = match &view.current {
        None => None,
        Some(cur) => match opts.iter().position(|(id, _)| id == cur) {
            Some(i) => Some(i),
            None => {
                opts.insert(0, (cur.clone(), format!("{cur} (not listed)")));
                Some(0)
            }
        },
    };
    (opts, sel)
}

fn pairs<'a>(es: impl IntoIterator<Item = &'a Entry>) -> Vec<(String, String)> {
    es.into_iter()
        .map(|e| (e.id.clone(), e.name.clone()))
        .collect()
}

/// The Terminal role: entries in the `TerminalEmulator` category by name;
/// the setting, else `foot.desktop` when installed, else `foot`.
fn terminal_view(role: usize, apps: &[Entry], setting: Result<Option<String>, String>) -> RoleView {
    let candidates = pairs(
        apps.iter()
            .filter(|e| e.categories.iter().any(|c| c == "TerminalEmulator")),
    );
    let (current, error) = match setting {
        Ok(Some(s)) => (Some(s), None),
        Ok(None) => {
            let id = format!("{}.desktop", rot_desktop::launch::DEFAULT_TERMINAL);
            let cur = if candidates.iter().any(|(i, _)| *i == id) {
                id
            } else {
                rot_desktop::launch::DEFAULT_TERMINAL.to_string()
            };
            (Some(cur), None)
        }
        Err(e) => (None, Some(e)),
    };
    RoleView {
        role,
        current,
        candidates,
        error,
    }
}

fn state_with(
    db: &MimeDb,
    assoc: &Associations,
    apps: &[Entry],
    terminal: Result<Option<String>, String>,
) -> MimeState {
    let mut terminal = Some(terminal);
    let roles = ROLES
        .iter()
        .enumerate()
        .map(|(i, r)| match r.mimes.first() {
            None => terminal_view(i, apps, terminal.take().unwrap_or(Ok(None))),
            Some(m) => RoleView {
                role: i,
                current: mime::default_app(db, assoc, apps, m).map(|e| e.id),
                candidates: pairs(mime::candidates(db, assoc, apps, m)),
                error: None,
            },
        })
        .collect();
    MimeState { roles }
}

pub fn read_state() -> Result<MimeState, String> {
    let terminal = Env::system()
        .map_err(|e| format!("{e:#}"))
        .and_then(|env| store::Layers::load(&env, Target::Rot))
        .map(|l| {
            l.effective(TERMINAL_KEY)
                .and_then(|v| v.as_str().map(String::from))
        });
    Ok(state_with(
        &MimeDb::load_system(),
        &Associations::load(),
        &rot_desktop::load_apps(),
        terminal,
    ))
}

pub fn act(op: &Op) -> Result<(), String> {
    let Op::MimeDefault { role, id } = op else {
        return Ok(());
    };
    let r = ROLES.get(*role).ok_or("no such role")?;
    if r.id == TERMINAL {
        let env = Env::system().map_err(|e| format!("{e:#}"))?;
        return store::write(
            &env,
            Target::Rot,
            TERMINAL_KEY,
            &toml::Value::from(id.as_str()),
        )
        .map(|_| ());
    }
    mime::set_default(id, r.mimes).map_err(|e| format!("{e:#}"))
}

