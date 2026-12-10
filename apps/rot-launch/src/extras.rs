use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use rot_calculate::Evaluator;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

use crate::rank::Ranker;

const CALC_PREFIX: char = '=';
const RUN_PREFIX: char = '>';
const WINDOW_PREFIX: &str = "w ";
const MAX_PATHS: usize = 50;
const MAX_WINDOWS: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Run(Vec<String>),
    Open(PathBuf),
    Focus(u64),
    Copy(String),
}

#[derive(Clone, Debug)]
pub struct Extra {
    pub name: String,
    pub detail: Option<String>,
    pub icon: Option<String>,
    pub act: Act,
    pub marks: Vec<std::ops::Range<usize>>,
}

#[derive(Clone, Debug)]
pub struct Window {
    pub id: u64,
    pub title: String,
    pub app_id: String,
}

pub enum Mode<'a> {
    Apps(&'a str),
    Calc(&'a str),
    Command { rest: &'a str, terminal: bool },
    Windows(&'a str),
    Path(&'a str),
}

pub fn mode(q: &str) -> Mode<'_> {
    let t = q.trim_start();
    if let Some(r) = t.strip_prefix(CALC_PREFIX) {
        Mode::Calc(r.trim())
    } else if let Some(r) = t.strip_prefix(RUN_PREFIX) {
        match r.strip_prefix(RUN_PREFIX) {
            Some(r) => Mode::Command {
                rest: r.trim(),
                terminal: true,
            },
            None => Mode::Command {
                rest: r.trim(),
                terminal: false,
            },
        }
    } else if let Some(r) = t.strip_prefix(WINDOW_PREFIX) {
        Mode::Windows(r.trim())
    } else if t.starts_with('/') || t.starts_with('~') {
        Mode::Path(t)
    } else {
        Mode::Apps(q)
    }
}

pub fn windows_now() -> Vec<Window> {
    let Ok(v) = rot_desktop::wm::request(serde_json::json!({"request": "windows"})) else {
        return Vec::new();
    };
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            Some(Window {
                id: w.get("id")?.as_u64()?,
                title: w.get("title")?.as_str()?.to_string(),
                app_id: w
                    .get("app_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            })
        })
        .collect()
}

#[derive(Default)]
pub struct Extras {
    eval: Option<Evaluator>,
    tried: bool,
    windows: Vec<Window>,
}

impl Extras {
    pub fn new(windows: Vec<Window>) -> Extras {
        Extras {
            eval: None,
            tried: false,
            windows,
        }
    }

    fn answer(&mut self, expr: &str) -> Option<String> {
        if !self.tried {
            self.tried = true;
            self.eval = Evaluator::from_user();
        }
        self.eval.as_mut()?.answer(expr)
    }

    pub fn calc(&mut self, expr: &str) -> Vec<Extra> {
        if expr.is_empty() {
            return Vec::new();
        }
        self.answer(expr)
            .map(|a| {
                vec![Extra {
                    name: a.clone(),
                    detail: Some(format!("{expr} \u{2014} Enter copies the answer")),
                    icon: Some("accessories-calculator".into()),
                    act: Act::Copy(a),
                    marks: Vec::new(),
                }]
            })
            .unwrap_or_default()
    }

    pub fn inline_calc(&mut self, q: &str) -> Vec<Extra> {
        let t = q.trim();
        let worth = t.chars().any(|c| c.is_ascii_digit())
            && t.chars()
                .any(|c| "+-*/^%()!<>&|=".contains(c) || c.is_alphabetic());
        if !worth {
            return Vec::new();
        }
        match self.answer(t) {
            Some(a) if a != t => self.calc(t),
            _ => Vec::new(),
        }
    }

    pub fn command(&self, rest: &str, terminal: bool) -> Vec<Extra> {
        if rest.is_empty() {
            return Vec::new();
        }
        let shell = vec!["sh".to_string(), "-c".to_string(), rest.to_string()];
        let argv = if terminal {
            rot_desktop::launch::in_terminal(&rot_desktop::launch::terminal(), &shell)
        } else {
            shell
        };
        vec![Extra {
            name: format!("Run {rest}"),
            detail: Some(if terminal {
                "In a terminal".into()
            } else {
                "As a shell command".into()
            }),
            icon: Some("utilities-terminal".into()),
            act: Act::Run(argv),
            marks: Vec::new(),
        }]
    }

    pub fn windows(&self, q: &str, limit: usize) -> Vec<Extra> {
        let mut cands = Ranker::default();
        for w in &self.windows {
            cands.add(&w.title, [w.app_id.as_str()]);
        }
        cands
            .rank(q, |_| 0)
            .into_iter()
            .filter_map(|r| self.windows.get(r.item).map(|w| (w, r.marks)))
            .take(limit)
            .map(|(w, marks)| Extra {
                marks,
                name: w.title.clone(),
                detail: Some(format!("Switch to window \u{2014} {}", w.app_id)),
                icon: (!w.app_id.is_empty()).then(|| w.app_id.clone()),
                act: Act::Focus(w.id),
            })
            .collect()
    }

    pub fn inline_windows(&self, q: &str) -> Vec<Extra> {
        if q.trim().is_empty() {
            return Vec::new();
        }
        self.windows(q, MAX_WINDOWS)
    }

    pub fn all_windows(&self, q: &str) -> Vec<Extra> {
        self.windows(q, usize::MAX)
    }
}

fn expand(p: &str) -> Option<PathBuf> {
    match p.strip_prefix('~') {
        Some(rest) => Some(
            rot_sys::fsutil::home()
                .ok()?
                .join(rest.trim_start_matches('/')),
        ),
        None => Some(PathBuf::from(p)),
    }
}

pub fn paths(q: &str) -> Vec<Extra> {
    let Some(full) = expand(q) else {
        return Vec::new();
    };
    let (dir, prefix): (PathBuf, String) = if q.ends_with('/') || q == "~" {
        (full, String::new())
    } else {
        match (full.parent(), full.file_name()) {
            (Some(d), Some(f)) => (d.to_path_buf(), f.to_string_lossy().to_lowercase()),
            _ => return Vec::new(),
        }
    };
    let Ok(read) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let hidden = prefix.starts_with('.');
    let mut found: Vec<(bool, String, PathBuf)> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let lower = name.to_lowercase();
            let shown = hidden || !name.starts_with('.');
            (shown && lower.starts_with(&prefix)).then(|| {
                let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
                (is_dir, name, e.path())
            })
        })
        .collect();
    found.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    found
        .into_iter()
        .take(MAX_PATHS)
        .map(|(is_dir, name, path)| Extra {
            name: if is_dir { format!("{name}/") } else { name },
            detail: Some(path.display().to_string()),
            icon: Some(if is_dir { "folder" } else { "text-x-generic" }.into()),
            act: Act::Open(path),
            marks: Vec::new(),
        })
        .collect()
}

pub fn perform(act: &Act) -> Result<()> {
    match act {
        Act::Run(argv) => rot_desktop::launch::launch(argv, None),
        Act::Open(p) => rot_desktop::launch::open_path(Path::new(p)),
        Act::Focus(id) => match rot_desktop::wm::action(&format!("focus_window {id}")) {
            Ok(_) => Ok(()),
            Err(e) => bail!("rot-wm: {e}"),
        },
        Act::Copy(text) => {
            let f = Cmd::tool("wl-copy")?
                .stdin_bytes(text.as_bytes())
                .capture(&CancelToken::new())?;
            if f.success() {
                Ok(())
            } else {
                bail!(f.describe_failure("wl-copy"))
            }
        }
    }
}
