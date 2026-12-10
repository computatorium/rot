use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::entry::{Entry, load_id, split_exec};
use crate::mime::{Associations, MimeDb, default_app};
use crate::wm;

pub const DEFAULT_TERMINAL: &str = "foot";

pub fn terminal_setting() -> Option<String> {
    rot_core::config::load(None).ok()?.desktop.terminal
}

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

pub fn terminal() -> Vec<String> {
    terminal_argv(terminal_setting().as_deref())
}

pub fn in_terminal(terminal: &[String], argv: &[String]) -> Vec<String> {
    let mut v = terminal.to_vec();
    v.push("-e".into());
    v.extend(argv.iter().cloned());
    v
}

pub fn launch(argv: &[String], cwd: Option<&Path>) -> Result<()> {
    let Some(program) = argv.first() else {
        bail!("nothing to run: the command is empty");
    };
    if cwd.is_none() && wm::socket().is_some() {
        match wm::spawn(argv) {
            Ok(()) => return Ok(()),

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
    cmd.detach_app().map(|_| ())
}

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

pub fn launch_entry(e: &Entry, files: &[PathBuf]) -> Result<()> {
    let cwd = e.path.as_deref().map(Path::new).filter(|p| p.is_dir());
    let term = if e.terminal { terminal() } else { Vec::new() };
    for argv in entry_commands(e, files, &term) {
        launch(&argv, cwd).with_context(|| format!("cannot start {}", e.name))?;
    }
    Ok(())
}

pub fn launch_action(e: &Entry, id: &str, files: &[PathBuf]) -> Result<()> {
    let argvs = e
        .action_command(id, files)
        .with_context(|| format!("{} has no action {id}", e.name))?;
    let cwd = e.path.as_deref().map(Path::new).filter(|p| p.is_dir());
    let term = if e.terminal { terminal() } else { Vec::new() };
    for argv in argvs {
        let argv = if e.terminal {
            in_terminal(&term, &argv)
        } else {
            argv
        };
        launch(&argv, cwd).with_context(|| format!("cannot start {}", e.name))?;
    }
    Ok(())
}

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

pub fn terminal_in(dir: &Path) -> Result<()> {
    launch(&terminal(), Some(dir))
}
