//! Default applications: `xdg-mime query default` / `xdg-mime default`
//! (which own `mimeapps.list`), candidates from the desktop entries that
//! declare the type (the launcher's parser, shared through rot-desktop).

use rot_desktop::Entry;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

use crate::live::Op;

pub struct Role {
    pub id: &'static str,
    pub label: &'static str,
    /// The first type picks the candidates and reads the current default;
    /// setting the default sets every type.
    pub mimes: &'static [&'static str],
}

/// There is no standard MIME type for a terminal emulator, so it has no row.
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
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleView {
    /// Index into [`ROLES`].
    pub role: usize,
    /// Desktop file id of the current default.
    pub current: Option<String>,
    /// (desktop file id, name), by name.
    pub candidates: Vec<(String, String)>,
    /// Why this role's default could not be read; the other roles are
    /// unaffected.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MimeState {
    pub roles: Vec<RoleView>,
}

/// Entries that say they open `mime`, as (id, name) by name.
pub fn candidates_for(entries: &[Entry], mime: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = entries
        .iter()
        .filter(|e| e.mime_types.iter().any(|m| m == mime))
        .map(|e| (e.id.clone(), e.name.clone()))
        .collect();
    v.sort_by_cached_key(|(id, name)| (name.to_lowercase(), id.clone()));
    v.dedup();
    v
}

/// The options of a role's combo box and the selected one. A current
/// default that no entry lists (uninstalled, or hidden) is still shown, so
/// the combo never claims something else is the default.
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

fn run(args: &[&str]) -> Result<String, String> {
    let cmd = Cmd::tool("xdg-mime")
        .map_err(|_| "xdg-mime is not installed (package xdg-utils)".to_string())?
        .args(args);
    let f = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("xdg-mime: {e:#}"))?;
    if f.success() {
        Ok(f.stdout_str())
    } else {
        Err(f.describe_failure("xdg-mime"))
    }
}

pub fn query_default(mime: &str) -> Result<Option<String>, String> {
    let out = run(&["query", "default", mime])?;
    Ok(Some(out.trim().to_string()).filter(|s| !s.is_empty()))
}

pub fn read_state() -> Result<MimeState, String> {
    let entries = rot_desktop::load_all(
        rot_desktop::find_files(&rot_desktop::app_dirs()),
        &rot_desktop::locale_keys(&rot_desktop::env_locale()),
        &rot_desktop::current_desktops(),
    );
    Ok(state_with(&entries, query_default))
}

/// One result per role: a failed query marks that role only.
fn state_with(
    entries: &[Entry],
    query: impl Fn(&str) -> Result<Option<String>, String>,
) -> MimeState {
    let roles = ROLES
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let (current, error) = match query(r.mimes[0]) {
                Ok(c) => (c, None),
                Err(e) => (None, Some(e)),
            };
            RoleView {
                role: i,
                current,
                candidates: candidates_for(entries, r.mimes[0]),
                error,
            }
        })
        .collect();
    MimeState { roles }
}

pub fn act(op: &Op) -> Result<(), String> {
    let Op::MimeDefault { role, id } = op else {
        return Ok(());
    };
    let r = ROLES.get(*role).ok_or("no such role")?;
    let mut args = vec!["default", id.as_str()];
    args.extend(r.mimes);
    run(&args).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str, mimes: &[&str]) -> Entry {
        Entry {
            id: id.into(),
            name: name.into(),
            generic_name: None,
            keywords: vec![],
            mime_types: mimes.iter().map(|s| s.to_string()).collect(),
            exec: vec![id.into()],
            icon: None,
            file: String::new(),
            terminal: false,
            path: None,
        }
    }

    #[test]
    fn one_failing_role_does_not_hide_the_others() {
        let st = state_with(&[], |m| {
            if m == ROLES[1].mimes[0] {
                Err("boom".into())
            } else {
                Ok(Some("a.desktop".into()))
            }
        });
        assert_eq!(st.roles.len(), ROLES.len());
        assert_eq!(st.roles[1].error.as_deref(), Some("boom"));
        assert_eq!(st.roles[0].current.as_deref(), Some("a.desktop"));
        assert!(st.roles[0].error.is_none() && st.roles[2].error.is_none());
    }

    #[test]
    fn candidates_are_the_entries_declaring_the_type_by_name() {
        let es = [
            entry("zed.desktop", "Zed", &["text/plain"]),
            entry("foot.desktop", "foot", &[]),
            entry(
                "ff.desktop",
                "Firefox",
                &["x-scheme-handler/http", "text/html"],
            ),
            entry("edit.desktop", "Edit", &["text/plain", "text/x-c"]),
        ];
        assert_eq!(
            candidates_for(&es, "text/plain"),
            [
                ("edit.desktop".to_string(), "Edit".to_string()),
                ("zed.desktop".to_string(), "Zed".to_string())
            ]
        );
        assert_eq!(candidates_for(&es, "x-scheme-handler/http").len(), 1);
        assert!(candidates_for(&es, "audio/flac").is_empty());
    }

    fn view(current: Option<&str>) -> RoleView {
        RoleView {
            role: 0,
            current: current.map(String::from),
            candidates: vec![
                ("a.desktop".into(), "A".into()),
                ("b.desktop".into(), "B".into()),
            ],
            error: None,
        }
    }

    #[test]
    fn current_default_is_selected_among_candidates() {
        let (opts, sel) = choices(&view(Some("b.desktop")));
        assert_eq!(opts.len(), 2);
        assert_eq!(sel, Some(1));
        assert_eq!(choices(&view(None)).1, None);
    }

    #[test]
    fn an_unlisted_default_is_shown_not_hidden() {
        let (opts, sel) = choices(&view(Some("old.desktop")));
        assert_eq!(sel, Some(0));
        assert_eq!(opts[0].1, "old.desktop (not listed)");
        assert_eq!(opts.len(), 3);
    }

    #[test]
    fn every_role_has_a_type_and_no_terminal_row() {
        assert!(ROLES.iter().all(|r| !r.mimes.is_empty()));
        assert!(ROLES.iter().all(|r| r.id != "terminal"));
    }
}
