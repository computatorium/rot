//! Login: greetd with tuigreet, as the installer writes
//! `/etc/greetd/config.toml`:
//!
//! ```toml
//! [terminal]
//! vt = 1
//! [default_session]
//! command = "tuigreet --time --remember --remember-user-session --asterisks --cmd sway"
//! user = "greeter"
//! ```
//!
//! The command line is parsed into a small model (default session and four
//! switches; every other option is kept as it was), changed, rendered and
//! validated. Writing needs root: the candidate goes to a private temporary
//! directory and `pkexec install -m 644` copies it over (argument vector,
//! no shell). Without `pkexec` the page shows the exact command and the
//! candidate stays on disk. Automatic login (`[initial_session]`) is never
//! offered or added.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, shell_quote};
use toml::{Table, Value};

use crate::live::Op;

pub const CONFIG: &str = "/etc/greetd/config.toml";
pub const SESSION_DIRS: [&str; 2] = ["/usr/share/wayland-sessions", "/usr/share/xsessions"];

const HEADER: &str = "# greetd. Written by Rot Settings (Login). The greeter runs as the \
unprivileged `greeter` user.\n";

/// The switches of the greeter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    /// `--time`
    Time,
    /// `--remember`: the last user name.
    Remember,
    /// `--remember-user-session`: each user's last session.
    RememberSession,
    /// `--asterisks`
    Asterisks,
}

impl Flag {
    fn option(self) -> &'static str {
        match self {
            Flag::Time => "--time",
            Flag::Remember => "--remember",
            Flag::RememberSession => "--remember-user-session",
            Flag::Asterisks => "--asterisks",
        }
    }
    const ALL: [Flag; 4] = [
        Flag::Time,
        Flag::Remember,
        Flag::RememberSession,
        Flag::Asterisks,
    ];
}

/// The tuigreet command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Greeter {
    pub time: bool,
    pub remember: bool,
    pub remember_session: bool,
    pub asterisks: bool,
    /// `--cmd`: what runs after login.
    pub cmd: Option<String>,
    /// Every other argument, in order.
    pub rest: Vec<String>,
}

impl Greeter {
    pub fn get(&self, f: Flag) -> bool {
        match f {
            Flag::Time => self.time,
            Flag::Remember => self.remember,
            Flag::RememberSession => self.remember_session,
            Flag::Asterisks => self.asterisks,
        }
    }
    pub fn set(&mut self, f: Flag, on: bool) {
        match f {
            Flag::Time => self.time = on,
            Flag::Remember => self.remember = on,
            Flag::RememberSession => self.remember_session = on,
            Flag::Asterisks => self.asterisks = on,
        }
    }

    /// `tuigreet …` → the model; an error when it is another greeter.
    pub fn parse(command: &str) -> Result<Greeter, String> {
        let words = split_words(command)?;
        let program = words.first().map_or("", |w| {
            Path::new(w)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
        });
        if program != "tuigreet" {
            return Err(format!(
                "The greeter is {program:?}, not tuigreet. Edit {CONFIG} by hand."
            ));
        }
        let mut g = Greeter::default();
        let mut it = words.into_iter().skip(1);
        while let Some(w) = it.next() {
            match w.as_str() {
                "--time" | "-t" => g.time = true,
                "--remember" | "-r" => g.remember = true,
                "--remember-user-session" => g.remember_session = true,
                "--asterisks" => g.asterisks = true,
                "--cmd" | "-c" => match it.next() {
                    Some(v) => g.cmd = Some(v),
                    None => return Err("--cmd needs a command".into()),
                },
                other => match other.strip_prefix("--cmd=") {
                    Some(v) => g.cmd = Some(v.to_string()),
                    None => g.rest.push(w),
                },
            }
        }
        Ok(g)
    }

    /// The command line for greetd.
    pub fn render(&self) -> String {
        let mut w = vec!["tuigreet".to_string()];
        for f in Flag::ALL {
            if self.get(f) {
                w.push(f.option().into());
            }
        }
        w.extend(self.rest.iter().map(|a| shell_quote(a)));
        if let Some(c) = &self.cmd {
            w.push("--cmd".into());
            w.push(shell_quote(c));
        }
        w.join(" ")
    }
}

/// Split like a POSIX shell without expansions: whitespace separates,
/// single quotes keep everything, double quotes keep everything but `\"`
/// and `\\`, a backslash escapes the next character.
pub fn split_words(s: &str) -> Result<Vec<String>, String> {
    let (mut out, mut cur, mut have) = (Vec::new(), String::new(), false);
    let mut cs = s.chars();
    while let Some(c) = cs.next() {
        match c {
            c if c.is_whitespace() => {
                if have {
                    out.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            '\'' => {
                have = true;
                loop {
                    match cs.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => return Err("unterminated quote in the greeter command".into()),
                    }
                }
            }
            '"' => {
                have = true;
                loop {
                    match cs.next() {
                        Some('"') => break,
                        Some('\\') => match cs.next() {
                            Some(c @ ('"' | '\\')) => cur.push(c),
                            Some(c) => {
                                cur.push('\\');
                                cur.push(c);
                            }
                            None => return Err("unterminated quote in the greeter command".into()),
                        },
                        Some(c) => cur.push(c),
                        None => return Err("unterminated quote in the greeter command".into()),
                    }
                }
            }
            '\\' => {
                have = true;
                match cs.next() {
                    Some(c) => cur.push(c),
                    None => return Err("trailing backslash in the greeter command".into()),
                }
            }
            c => {
                have = true;
                cur.push(c);
            }
        }
    }
    if have {
        out.push(cur);
    }
    Ok(out)
}

/// A session of the display manager lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub name: String,
    /// What `--cmd` takes: the `Exec` line; X11 sessions run through
    /// tuigreet's own default wrapper.
    pub command: String,
    pub x11: bool,
}

/// Name and Exec of a `.desktop` session file; none when hidden.
pub fn parse_session(text: &str, x11: bool) -> Option<Session> {
    let (mut name, mut exec, mut hidden, mut inside) = (None, None, false, false);
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            inside = l == "[Desktop Entry]";
        } else if inside && let Some((k, v)) = l.split_once('=') {
            match k.trim() {
                "Name" if name.is_none() => name = Some(v.trim().to_string()),
                "Exec" => exec = Some(v.trim().to_string()),
                "Hidden" | "NoDisplay" if v.trim() == "true" => hidden = true,
                _ => {}
            }
        }
    }
    let exec = exec.filter(|e| !e.is_empty())?;
    if hidden {
        return None;
    }
    let command = if x11 {
        format!("startx /usr/bin/env {exec}")
    } else {
        exec
    };
    Some(Session {
        name: name.unwrap_or_else(|| command.clone()),
        command,
        x11,
    })
}

/// The sessions of every directory (Wayland first), by name.
pub fn read_sessions(dirs: &[PathBuf]) -> Vec<Session> {
    let mut out = Vec::new();
    for dir in dirs {
        let x11 = dir.file_name().is_some_and(|n| n == "xsessions");
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|d| {
                d.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        let mut found: Vec<Session> = files
            .iter()
            .filter_map(|p| rot_sys::fsutil::read_capped(p, 1 << 20).ok())
            .filter_map(|t| parse_session(&t, x11))
            .collect();
        found.sort_by_key(|a| a.name.to_lowercase());
        out.extend(found);
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginState {
    pub greeter: Greeter,
    pub sessions: Vec<Session>,
    /// The file has an `[initial_session]` (automatic login), which
    /// Settings neither offers nor touches.
    pub autologin: bool,
}

fn command_of(t: &Table) -> Option<&str> {
    t.get("default_session")?
        .as_table()?
        .get("command")?
        .as_str()
}

pub fn parse_state(text: &str, sessions: Vec<Session>) -> Result<LoginState, String> {
    let t: Table = toml::from_str(text).map_err(|e| format!("{CONFIG}: {}", e.message()))?;
    let command =
        command_of(&t).ok_or_else(|| format!("{CONFIG} has no default_session command"))?;
    Ok(LoginState {
        greeter: Greeter::parse(command)?,
        sessions,
        autologin: t.contains_key("initial_session"),
    })
}

/// Reads the file (blocks briefly; worker thread).
pub fn read_state(path: &Path, dirs: &[PathBuf]) -> Result<LoginState, String> {
    let text = rot_sys::fsutil::read_opt(path)
        .map_err(|e| format!("{}: {e:#}", path.display()))?
        .ok_or_else(|| {
            format!(
                "{} does not exist: greetd is not set up on this system.",
                path.display()
            )
        })?;
    parse_state(&text, read_sessions(dirs))
}

/// The checks a candidate passes before it may replace the file: TOML, the
/// keys greetd needs, a tuigreet command, and no automatic login that the
/// old file did not have.
pub fn validate(text: &str, old: Option<&str>) -> Result<(), String> {
    let t: Table = toml::from_str(text).map_err(|e| format!("not valid TOML: {}", e.message()))?;
    let ds = t
        .get("default_session")
        .and_then(Value::as_table)
        .ok_or("greetd needs a [default_session] table")?;
    let command = ds
        .get("command")
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty())
        .ok_or("[default_session] needs a command")?;
    ds.get("user")
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
        .ok_or("[default_session] needs a user")?;
    let g = Greeter::parse(command)?;
    if g.cmd.as_deref().is_some_and(|c| c.trim().is_empty()) {
        return Err("--cmd is empty".into());
    }
    if let Some(vt) = t
        .get("terminal")
        .and_then(Value::as_table)
        .and_then(|t| t.get("vt"))
    {
        let ok = match vt {
            Value::Integer(n) => *n >= 1,
            Value::String(s) => ["current", "next", "none"].contains(&s.as_str()),
            _ => false,
        };
        if !ok {
            return Err("[terminal] vt is a number, \"current\", \"next\" or \"none\"".into());
        }
    }
    let had = old
        .and_then(|o| toml::from_str::<Table>(o).ok())
        .is_some_and(|o| o.contains_key("initial_session"));
    if t.contains_key("initial_session") && !had {
        return Err("automatic login is not offered".into());
    }
    Ok(())
}

/// The file after `op`: the old text with the greeter command changed.
pub fn apply(text: &str, op: &Op) -> Result<String, String> {
    let mut t: Table = toml::from_str(text).map_err(|e| format!("{CONFIG}: {}", e.message()))?;
    let mut g = Greeter::parse(command_of(&t).ok_or("no default_session command")?)?;
    match op {
        Op::LoginFlag { flag, on } => g.set(*flag, *on),
        Op::LoginSession { command } => {
            if command.trim().is_empty() || command.contains(['\n', '\r']) {
                return Err("That session has no command.".into());
            }
            g.cmd = Some(command.clone());
        }
        _ => return Err("not a login setting".into()),
    }
    t.get_mut("default_session")
        .and_then(Value::as_table_mut)
        .ok_or("no [default_session]")?
        .insert("command".into(), Value::String(g.render()));
    let body = toml::to_string(&t).map_err(|e| format!("cannot write the file: {e}"))?;
    let out = format!("{HEADER}{body}");
    validate(&out, Some(text))?;
    Ok(out)
}

/// Why installing failed; `keep` leaves the candidate on disk for the
/// command the message shows.
pub struct Fail {
    pub keep: bool,
    pub msg: String,
}

/// A private directory (mode 0700, created exclusively) with the candidate
/// in it (mode 0600).
fn stage(text: &str) -> Result<(PathBuf, PathBuf), String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let nanos = rot_core::fmt::now();
    let dir = std::env::temp_dir().join(format!(
        "rot-settings-greetd-{}-{nanos}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let file = dir.join("config.toml");
    let w = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)
        .and_then(|mut f| f.write_all(text.as_bytes()));
    match w {
        Ok(()) => Ok((dir, file)),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(format!("{}: {e}", file.display()))
        }
    }
}

/// `pkexec install -m 644 <candidate> <dest>`.
pub fn pkexec_install(candidate: &Path, dest: &Path) -> Result<(), Fail> {
    let by_hand = format!(
        "sudo install -m 644 {} {}",
        shell_quote(&candidate.to_string_lossy()),
        shell_quote(&dest.to_string_lossy())
    );
    let (Ok(pkexec), Ok(install)) = (Cmd::tool("pkexec"), Cmd::tool("install")) else {
        return Err(Fail {
            keep: true,
            msg: format!("pkexec (polkit) is not installed. Run this in a terminal: {by_hand}"),
        });
    };
    let cmd = pkexec
        .arg(install.program())
        .args(["-m", "644"])
        .arg(candidate)
        .arg(dest);
    let f = cmd.capture(&CancelToken::new()).map_err(|e| Fail {
        keep: false,
        msg: format!("pkexec install: {e:#}"),
    })?;
    if f.success() {
        Ok(())
    } else {
        Err(Fail {
            keep: false,
            msg: f.describe_failure("pkexec install"),
        })
    }
}

/// Change `dest` by `op`: read, modify, validate, stage, install.
pub fn change(
    dest: &Path,
    op: &Op,
    install: &dyn Fn(&Path, &Path) -> Result<(), Fail>,
) -> Result<(), String> {
    let old = rot_sys::fsutil::read_opt(dest)
        .map_err(|e| format!("{}: {e:#}", dest.display()))?
        .ok_or_else(|| format!("{} does not exist.", dest.display()))?;
    let new = apply(&old, op)?;
    // The same settings: nothing to install (and no password prompt).
    if toml::from_str::<Table>(&new).ok() == toml::from_str::<Table>(&old).ok() {
        return Ok(());
    }
    let (dir, file) = stage(&new)?;
    let r = install(&file, dest);
    match r {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&dir);
            Ok(())
        }
        Err(f) => {
            if !f.keep {
                let _ = std::fs::remove_dir_all(&dir);
            }
            Err(f.msg)
        }
    }
}

/// The action of the Login page's controls (on a worker thread; polkit may
/// wait for a password).
pub fn act(op: &Op) -> Result<(), String> {
    change(Path::new(CONFIG), op, &pkexec_install)
}

