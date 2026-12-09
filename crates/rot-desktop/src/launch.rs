//! Starting applications and opening files.
//!
//! Inside a Rot session (`ROT_WM_SOCK` set) the compositor starts the
//! program (`spawn` action, [`crate::wm::spawn`]), so the session
//! environment and rot-wm's argument rules apply and it is not our child.
//! Otherwise, when rot-wm cannot be reached, or when the program needs a
//! working directory, it is started here with
//! [`rot_sys::process::Cmd::detach`]. `Terminal=true` applications run
//! in the Default-applications "Terminal" role (`rot.toml [desktop]
//! terminal`, `foot` when unset) as `<terminal> -e <program> <args>`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::entry::{Entry, load_id, split_exec};
use crate::mime::{Associations, MimeDb, default_app};
use crate::wm;

/// The terminal used when `rot.toml` names none.
pub const DEFAULT_TERMINAL: &str = "foot";

/// `rot.toml [desktop] terminal` as written (machine and user layers).
pub fn terminal_setting() -> Option<String> {
    rot_core::config::load(None).ok()?.desktop.terminal
}

/// The terminal's argument vector for a setting: a desktop file id
/// (`foot.desktop`: its `Exec` without field codes) or a command line
/// split per the Desktop Entry `Exec` rules.
pub fn terminal_argv(setting: Option<&str>) -> Vec<String> {
    let from = |s: &str| -> Option<Vec<String>> {
        let argv = if s.ends_with(".desktop") {
            load_id(s)?.command(&[]).swap_remove(0)
        } else {
            split_exec(s)?
        };
        (!argv.is_empty()).then_some(argv)
    };
    setting
        .and_then(from)
        .unwrap_or_else(|| vec![DEFAULT_TERMINAL.to_string()])
}

/// The configured terminal ([`terminal_setting`], [`terminal_argv`]).
pub fn terminal() -> Vec<String> {
    terminal_argv(terminal_setting().as_deref())
}

/// `argv` run inside `terminal` (`<terminal> -e <argv>`).
pub fn in_terminal(terminal: &[String], argv: &[String]) -> Vec<String> {
    let mut v = terminal.to_vec();
    v.push("-e".into());
    v.extend(argv.iter().cloned());
    v
}

/// Start `argv` detached: through rot-wm when in a session and no `cwd`
/// is needed, else (or when rot-wm cannot be reached) here.
pub fn launch(argv: &[String], cwd: Option<&Path>) -> Result<()> {
    let Some(program) = argv.first() else {
        bail!("nothing to run: the command is empty");
    };
    if cwd.is_none() && wm::socket().is_some() {
        match wm::spawn(argv) {
            Ok(()) => return Ok(()),
            // Socket unusable: start it here.
            Err(wm::Error::Unreachable(_)) => {}
            Err(wm::Error::Refused(why)) => bail!("rot-wm could not start {program}: {why}"),
        }
    }
    let name = program.as_str();
    let path = rot_sys::tools::find(name).with_context(|| {
        format!("cannot start {name}: it is not installed (not found in PATH); install it or choose another program")
    })?;
    let mut cmd = rot_sys::process::Cmd::path(path).args(argv.iter().skip(1));
    if let Some(dir) = cwd {
        cmd = cmd.cwd(dir);
    }
    cmd.detach().map(|_| ())
}

/// The commands that run `e` on `files` (none: just start it), wrapped in
/// `terminal` for `Terminal=true` entries.
pub fn entry_commands(e: &Entry, files: &[PathBuf], terminal: &[String]) -> Vec<Vec<String>> {
    e.command(files)
        .into_iter()
        .map(|argv| {
            if e.terminal {
                in_terminal(terminal, &argv)
            } else {
                argv
            }
        })
        .collect()
}

/// Start desktop entry `e` on `files` (field codes expanded per the spec,
/// one instance per file for `%f`/`%u`), in its `Path=` directory if it
/// names one.
pub fn launch_entry(e: &Entry, files: &[PathBuf]) -> Result<()> {
    let cwd = e.path.as_deref().map(Path::new).filter(|p| p.is_dir());
    let term = if e.terminal { terminal() } else { Vec::new() };
    for argv in entry_commands(e, files, &term) {
        launch(&argv, cwd).with_context(|| format!("cannot start {}", e.name))?;
    }
    Ok(())
}

/// Open each `(file, type)` with the default application for its type
/// ([`crate::mime::default_app`]); files that share one go to a single
/// launch. `xdg-open` for files whose type has no application. Returns
/// one message per failure.
pub fn open_files(
    db: &MimeDb,
    assoc: &Associations,
    apps: &[Entry],
    files: &[(PathBuf, String)],
) -> Vec<String> {
    let mut errors = Vec::new();
    let mut groups: Vec<(Option<Entry>, Vec<PathBuf>)> = Vec::new();
    for (path, mime) in files {
        let entry = default_app(db, assoc, apps, mime);
        let id = entry.as_ref().map(|e| e.id.clone());
        match groups
            .iter_mut()
            .find(|(e, _)| e.as_ref().map(|e| &e.id) == id.as_ref())
        {
            Some((_, v)) => v.push(path.clone()),
            None => groups.push((entry, vec![path.clone()])),
        }
    }
    for (entry, paths) in groups {
        match entry {
            Some(e) => {
                if let Err(err) = launch_entry(&e, &paths) {
                    errors.push(format!("{err:#}"));
                }
            }
            None => {
                for p in paths {
                    let argv = ["xdg-open".to_string(), p.to_string_lossy().into_owned()];
                    if let Err(err) = launch(&argv, None) {
                        errors.push(format!(
                            "{}: no application is set for this type and xdg-open failed: {err:#}",
                            p.display()
                        ));
                    }
                }
            }
        }
    }
    errors
}

/// Open one file with its default application (reads the MIME database,
/// the associations and the application list; for occasional use).
pub fn open_path(path: &Path) -> Result<()> {
    let db = MimeDb::load_system();
    let mime = db.type_of_path(path, path.is_dir()).to_string();
    let errors = open_files(
        &db,
        &Associations::load(),
        &crate::entry::load_apps(),
        &[(path.to_path_buf(), mime)],
    );
    match errors.into_iter().next() {
        Some(e) => bail!(e),
        None => Ok(()),
    }
}

/// The commands that open `uri` with its scheme's handler: the default
/// application for `x-scheme-handler/<scheme>` (`mimeapps.list`), else
/// `xdg-open`. `None` when `uri` has no scheme.
pub fn uri_commands(
    db: &MimeDb,
    assoc: &Associations,
    apps: &[Entry],
    uri: &str,
    terminal: &[String],
) -> Option<Vec<Vec<String>>> {
    let scheme = rot_core::uri::scheme(uri)?;
    let handler = default_app(db, assoc, apps, &format!("x-scheme-handler/{scheme}"));
    Some(match handler {
        Some(e) => e
            .command_uris(&[uri.to_string()])
            .into_iter()
            .map(|argv| {
                if e.terminal {
                    in_terminal(terminal, &argv)
                } else {
                    argv
                }
            })
            .collect(),
        None => vec![vec!["xdg-open".to_string(), uri.to_string()]],
    })
}

/// Open a link: `file:` URIs like [`open_path`], every other scheme with
/// the default handler for `x-scheme-handler/<scheme>` or `xdg-open`.
pub fn open_uri(uri: &str) -> Result<()> {
    if let Some(path) = rot_core::uri::file_uri_path(uri) {
        return open_path(&path);
    }
    let db = MimeDb::load_system();
    let commands = uri_commands(
        &db,
        &Associations::load(),
        &crate::entry::load_apps(),
        uri,
        &terminal(),
    )
    .with_context(|| format!("cannot open {uri}: it is not a URI with a scheme such as https:"))?;
    for argv in commands {
        launch(&argv, None).with_context(|| format!("cannot open {uri}"))?;
    }
    Ok(())
}

/// Start the configured terminal in `dir`.
pub fn terminal_in(dir: &Path) -> Result<()> {
    launch(&terminal(), Some(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(exec: &[&str], terminal: bool) -> Entry {
        Entry {
            id: "v.desktop".into(),
            name: "Viewer".into(),
            exec: exec.iter().map(|s| s.to_string()).collect(),
            terminal,
            ..Entry::default()
        }
    }

    #[test]
    fn field_codes_expand_and_terminal_entries_get_the_terminal() {
        let foot = ["foot".to_string()];
        let e = entry(&["viewer", "--new-window", "%F"], false);
        assert_eq!(
            entry_commands(&e, &[PathBuf::from("/a b"), PathBuf::from("/c")], &foot),
            [["viewer", "--new-window", "/a b", "/c"]]
        );
        let single = entry(&["one", "%f"], false);
        assert_eq!(
            entry_commands(&single, &[PathBuf::from("/a"), PathBuf::from("/b")], &foot).len(),
            2,
            "%f opens one file per invocation"
        );
        let t = entry(&["htop", "-d", "5"], true);
        assert_eq!(
            entry_commands(&t, &[], &foot),
            [["foot", "-e", "htop", "-d", "5"]]
        );
    }

    #[test]
    fn links_use_the_scheme_handler_or_xdg_open() {
        let db = MimeDb::from_globs("");
        let browser = Entry {
            id: "browser.desktop".into(),
            name: "Browser".into(),
            exec: vec!["browser".into(), "%u".into()],
            ..Entry::default()
        };
        let assoc = Associations::from_texts(&[
            "[Default Applications]\nx-scheme-handler/https=browser.desktop\n",
        ]);
        let apps = [browser];
        let term = ["foot".to_string()];
        assert_eq!(
            uri_commands(&db, &assoc, &apps, "https://rot.example/a b", &term),
            Some(vec![vec![
                "browser".into(),
                "https://rot.example/a b".into()
            ]])
        );
        assert_eq!(
            uri_commands(&db, &assoc, &apps, "mailto:a@b.c", &term),
            Some(vec![vec!["xdg-open".into(), "mailto:a@b.c".into()]])
        );
        assert_eq!(uri_commands(&db, &assoc, &apps, "no scheme", &term), None);
    }

    #[test]
    fn the_terminal_role_is_a_command_or_falls_back_to_foot() {
        assert_eq!(
            terminal_argv(Some("alacritty --class \"x y\"")),
            ["alacritty", "--class", "x y"]
        );
        assert_eq!(terminal_argv(None), [DEFAULT_TERMINAL]);
        assert_eq!(terminal_argv(Some("no-such.desktop")), [DEFAULT_TERMINAL]);
    }
}
