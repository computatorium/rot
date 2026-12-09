//! Opening files: the default application for the type (`xdg-mime query
//! default`, the same source as Rot Settings' Default applications), its
//! desktop entry through rot-desktop, started detached like rot-launch does;
//! `xdg-open` when no application is registered.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use rot_desktop::Entry;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

/// All launchable desktop entries (read on a worker at start).
pub fn load_apps() -> Vec<Entry> {
    rot_desktop::load_all(
        rot_desktop::find_files(&rot_desktop::app_dirs()),
        &rot_desktop::locale_keys(&rot_desktop::env_locale()),
        &rot_desktop::current_desktops(),
    )
}

/// Entries that open `mime`: those listing it, and for `text/*` those that
/// open `text/plain`. By name.
pub fn candidates<'a>(apps: &'a [Entry], mime: &str) -> Vec<&'a Entry> {
    let mut v: Vec<&Entry> = apps
        .iter()
        .filter(|e| {
            e.mime_types
                .iter()
                .any(|m| m == mime || (mime.starts_with("text/") && m == "text/plain"))
        })
        .collect();
    v.sort_by_cached_key(|e| (e.name.to_lowercase(), e.id.clone()));
    v.dedup_by(|a, b| a.id == b.id);
    v
}

/// Desktop file id of the default application for `mime`.
pub fn default_id(mime: &str) -> Option<String> {
    let f = Cmd::tool("xdg-mime")
        .ok()?
        .args(["query", "default", mime])
        .capture(&CancelToken::new())
        .ok()?;
    let id = f.stdout_str().trim().to_string();
    (f.success() && !id.is_empty()).then_some(id)
}

/// The commands that open `files` with `e` (field codes expanded by
/// rot-desktop). `Terminal=true` entries run in `terminal`.
pub fn commands_for(e: &Entry, files: &[PathBuf], terminal: &str) -> Vec<Vec<String>> {
    e.command(files)
        .into_iter()
        .map(|argv| {
            if e.terminal {
                [terminal.to_string(), "-e".to_string()]
                    .into_iter()
                    .chain(argv)
                    .collect()
            } else {
                argv
            }
        })
        .collect()
}

/// Start `argv` in its own session with standard streams closed and signal
/// mask cleared, so it outlives the window and gets no stray signals.
pub fn spawn_detached(argv: &[String], cwd: Option<&Path>) -> Result<()> {
    let Some(first) = argv.first() else {
        bail!("nothing to run");
    };
    let prog = rot_sys::tools::find(first)
        .with_context(|| format!("{first} is not installed (not found in PATH)"))?;
    let mut cmd = Command::new(&prog);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    // SAFETY: runs in the forked child before exec; only async-signal-safe
    // calls (sigemptyset, sigprocmask, setsid).
    unsafe {
        cmd.pre_exec(|| {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting {}", prog.display()))?;
    // Reap without blocking the caller.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Open `files` (all of one type) with `entry`.
pub fn open_with(entry: &Entry, files: &[PathBuf], terminal: &str) -> Result<()> {
    let cwd = entry.path.as_deref().map(Path::new).filter(|p| p.is_dir());
    for argv in commands_for(entry, files, terminal) {
        spawn_detached(&argv, cwd).with_context(|| format!("opening with {}", entry.name))?;
    }
    Ok(())
}

/// Open each file with its default application; files that share one are
/// passed to a single instance. Falls back to `xdg-open` per file.
pub fn open_default(apps: &[Entry], files: &[(PathBuf, String)], terminal: &str) -> Vec<String> {
    let mut errors = Vec::new();
    let mut groups: Vec<(Option<&Entry>, Vec<PathBuf>)> = Vec::new();
    for (path, mime) in files {
        let entry = default_id(mime).and_then(|id| apps.iter().find(|e| e.id == id));
        match groups
            .iter_mut()
            .find(|(e, _)| e.map(|e| &e.id) == entry.map(|e| &e.id))
        {
            Some((_, v)) => v.push(path.clone()),
            None => groups.push((entry, vec![path.clone()])),
        }
    }
    for (entry, paths) in groups {
        match entry {
            Some(e) => {
                if let Err(err) = open_with(e, &paths, terminal) {
                    errors.push(format!("{err:#}"));
                }
            }
            None => {
                for p in paths {
                    let argv = vec!["xdg-open".to_string(), p.to_string_lossy().into_owned()];
                    if let Err(err) = spawn_detached(&argv, None) {
                        errors.push(format!(
                            "{}: no default application is set and xdg-open failed: {err:#}",
                            p.display()
                        ));
                    }
                }
            }
        }
    }
    errors
}

/// Start the terminal in `dir`.
pub fn terminal_here(terminal: &str, dir: &Path) -> Result<()> {
    spawn_detached(
        &[
            terminal.to_string(),
            "--working-directory".to_string(),
            dir.to_string_lossy().into_owned(),
        ],
        Some(dir),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str, mimes: &[&str], terminal: bool) -> Entry {
        Entry {
            id: id.into(),
            name: name.into(),
            generic_name: None,
            keywords: vec![],
            mime_types: mimes.iter().map(|s| s.to_string()).collect(),
            exec: vec!["viewer".into(), "--new-window".into(), "%F".into()],
            icon: None,
            file: String::new(),
            terminal,
            path: None,
        }
    }

    #[test]
    fn candidates_match_the_type_and_text_falls_back_to_plain() {
        let apps = vec![
            entry("b.desktop", "Zed", &["text/plain"], false),
            entry("a.desktop", "Ark", &["application/zip"], false),
            entry("c.desktop", "Img", &["image/png"], false),
        ];
        let names = |m: &str| -> Vec<&str> {
            candidates(&apps, m)
                .iter()
                .map(|e| e.name.as_str())
                .collect()
        };
        assert_eq!(names("image/png"), ["Img"]);
        assert_eq!(names("text/x-rust"), ["Zed"]);
        assert_eq!(names("application/zip"), ["Ark"]);
        assert!(names("video/mp4").is_empty());
    }

    #[test]
    fn field_codes_expand_and_terminal_entries_get_a_terminal() {
        let e = entry("v.desktop", "Viewer", &[], false);
        assert_eq!(
            commands_for(&e, &[PathBuf::from("/a b"), PathBuf::from("/c")], "foot"),
            [["viewer", "--new-window", "/a b", "/c"]]
        );
        let mut single = entry("s.desktop", "Single", &[], false);
        single.exec = vec!["one".into(), "%f".into()];
        assert_eq!(
            commands_for(&single, &[PathBuf::from("/a"), PathBuf::from("/b")], "foot").len(),
            2,
            "%f opens one file per invocation"
        );
        let t = entry("t.desktop", "Tui", &[], true);
        assert_eq!(
            commands_for(&t, &[PathBuf::from("/x")], "foot"),
            [["foot", "-e", "viewer", "--new-window", "/x"]]
        );
    }
}
