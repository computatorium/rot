use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};

use rot_core::watch::{self, Drained};
use rot_theme::Tokens;

pub fn relevant_name(name: &OsStr) -> bool {
    let n = name.to_string_lossy();
    n.ends_with(".toml") || n == "schemes.json"
}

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
                let _ = self.inner.add(a, watch::CONFIG);
            }
        }
        new
    }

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

        if self.arm() || overflow {
            note("rot.toml".into());
        }
        changed
    }
}

#[derive(Debug, PartialEq)]
pub enum Reload {
    Changed(Box<Tokens>),

    Unchanged,

    Invalid(String),
}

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
