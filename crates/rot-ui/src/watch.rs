//! Live configuration: watch `~/.config/rot`, `/etc/rot` and the palette
//! directories. A change reloads the tokens (`rot.toml`, palettes) and
//! tells the app which `<component>.toml` changed
//! ([`crate::App::config_changed`]), so every component reloads its own
//! file through the same mechanism.
//!
//! The inotify mechanism is `rot_core::watch`; this module is the
//! appearance policy on top of it: which directories, which names matter,
//! and how a directory that does not exist yet is covered. The platform
//! layer registers [`Watcher::fd`] on its calloop loop. When it becomes
//! readable, [`Watcher::drain`] says whether a relevant file changed; the
//! tokens are then reloaded with [`crate::theme::load_tokens`] and fed
//! through [`ThemeWatch::apply`]: a valid, different result repaints every
//! window ([`crate::Ui::set_tokens`]); an invalid one keeps the last good
//! theme and is reported once on stderr as a single line.
//!
//! Editors and `rot theme apply` replace files by rename, so directories are
//! watched (close-after-write, moved-in, deleted), not files. A directory
//! that does not exist yet is covered by watching its nearest existing
//! ancestor until it appears.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};

use rot_core::watch::{self, Drained};
use rot_theme::Tokens;

/// Is a change to this file name a possible appearance change?
pub fn relevant_name(name: &OsStr) -> bool {
    let n = name.to_string_lossy();
    n.ends_with(".toml") || n == "schemes.json"
}

/// Directories whose files make up the appearance.
pub fn appearance_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(user) = rot_core::config::user_path()
        && let Some(d) = user.parent()
    {
        dirs.push(d.to_path_buf());
    }
    if let Some(d) = Path::new(rot_core::config::MACHINE_PATH).parent() {
        dirs.push(d.to_path_buf());
    }
    let themes = rot_core::appearance::themes_dir();
    dirs.push(themes.join("palettes"));
    dirs.push(themes);
    dirs
}

/// The appearance directories on a [`rot_core::watch::Watcher`].
pub struct Watcher {
    inner: watch::Watcher,
    wanted: Vec<PathBuf>,
    armed: HashSet<PathBuf>,
}

impl Watcher {
    pub fn new(dirs: Vec<PathBuf>) -> io::Result<Watcher> {
        let mut w = Watcher {
            inner: watch::Watcher::new()?,
            wanted: dirs,
            armed: HashSet::new(),
        };
        w.arm();
        Ok(w)
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.inner.fd()
    }

    /// Watch every wanted directory that exists now; for the ones that do
    /// not, watch the nearest existing ancestor. True if a wanted directory
    /// became watched just now.
    fn arm(&mut self) -> bool {
        let mut new = false;
        for d in self.wanted.clone() {
            if self.armed.contains(&d) {
                continue;
            }
            if d.is_dir() {
                if self.inner.add(&d, watch::CONFIG).is_ok() {
                    self.armed.insert(d);
                    new = true;
                }
            } else if let Some(a) = d.ancestors().skip(1).find(|a| a.is_dir()) {
                // A failure leaves the directory unwatched, as before.
                let _ = self.inner.add(a, watch::CONFIG);
            }
        }
        new
    }

    /// Read all pending events: the names of the `.toml` (and scheme) files
    /// that changed, without duplicates. A directory that just appeared
    /// reports `rot.toml` (everything in it may be new); so does a lost
    /// event queue.
    pub fn drain(&mut self) -> Vec<String> {
        let Drained { events, overflow } = self.inner.drain();
        let mut changed: Vec<String> = Vec::new();
        let mut note = |n: String| {
            if !changed.contains(&n) {
                changed.push(n);
            }
        };
        for name in events.iter().filter_map(|e| e.name.as_deref()) {
            if relevant_name(name) {
                note(name.to_string_lossy().into_owned());
            }
        }
        // Something appeared in an ancestor: a missing directory may
        // exist now.
        if self.arm() || overflow {
            note("rot.toml".into());
        }
        changed
    }
}

/// What a reload attempt came to.
#[derive(Debug, PartialEq)]
pub enum Reload {
    /// A valid, different theme: apply it.
    Changed(Box<Tokens>),
    /// Valid but identical, or the same error as last time.
    Unchanged,
    /// The files are invalid (first time this message): keep the last good
    /// theme and log this one line.
    Invalid(String),
}

/// Remembers the last good tokens and the last reported error.
pub struct ThemeWatch {
    last: Tokens,
    last_error: Option<String>,
}

impl ThemeWatch {
    pub fn new(current: &Tokens) -> ThemeWatch {
        ThemeWatch {
            last: current.clone(),
            last_error: None,
        }
    }

    pub fn apply(&mut self, loaded: anyhow::Result<Tokens>) -> Reload {
        match loaded {
            Ok(t) => {
                self.last_error = None;
                if t == self.last {
                    Reload::Unchanged
                } else {
                    self.last = t.clone();
                    Reload::Changed(Box::new(t))
                }
            }
            Err(e) => {
                let msg = format!("{e:#}").replace('\n', " ");
                if self.last_error.as_deref() == Some(&msg) {
                    Reload::Unchanged
                } else {
                    self.last_error = Some(msg.clone());
                    Reload::Invalid(format!(
                        "rot-ui: appearance: {msg}; keeping the last good theme"
                    ))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::builtin_tokens;

    #[test]
    fn invalid_files_keep_the_last_good_theme_and_log_once() {
        let good = builtin_tokens();
        let mut w = ThemeWatch::new(&good);
        assert_eq!(w.apply(Ok(good.clone())), Reload::Unchanged);
        let bad = || {
            Err(anyhow::anyhow!(
                "rot.toml: appearance.density: unknown value"
            ))
        };
        let Reload::Invalid(line) = w.apply(bad()) else {
            panic!("first error is reported");
        };
        assert!(!line.contains('\n'));
        assert!(line.contains("keeping the last good theme"), "{line}");
        assert_eq!(w.apply(bad()), Reload::Unchanged, "same error: silent");
        // Recovery with a different theme applies it.
        let mut next = good.clone();
        next.motion.enabled = !next.motion.enabled;
        assert_eq!(w.apply(Ok(next.clone())), Reload::Changed(Box::new(next)));
        // A new error after recovery is reported again.
        assert!(matches!(w.apply(bad()), Reload::Invalid(_)));
    }

    #[test]
    fn only_config_and_scheme_files_are_relevant() {
        assert!(relevant_name(OsStr::new("rot.toml")));
        assert!(!relevant_name(OsStr::new(".rot.toml.swp")));
        assert!(relevant_name(OsStr::new("dark.toml")));
        assert!(relevant_name(OsStr::new("schemes.json")));
        assert!(!relevant_name(OsStr::new("notes.txt")));
    }

    #[test]
    fn real_inotify_sees_a_rename_into_place_and_a_late_directory() {
        let base = std::env::temp_dir().join(format!("rot-ui-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let dir = base.join("cfg/rot");
        let mut w = Watcher::new(vec![dir.clone()]).unwrap();
        assert!(w.drain().is_empty(), "nothing yet");
        // The directory appears (first `rot theme apply`).
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(w.drain(), ["rot.toml"], "the directory is now watched");
        // Atomic replace: write a temp file, rename it over rot.toml.
        rot_sys::fsutil::atomic_write(
            &dir.join(".rot.toml.tmp"),
            "[appearance]\n".as_bytes(),
            0o644,
        )
        .unwrap();
        assert!(w.drain().is_empty(), "temp file is not a config file");
        std::fs::rename(dir.join(".rot.toml.tmp"), dir.join("rot.toml")).unwrap();
        assert_eq!(w.drain(), ["rot.toml"], "rename into place is seen");
        assert!(w.drain().is_empty(), "events are consumed");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
