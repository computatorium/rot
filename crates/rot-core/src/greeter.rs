use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use rot_sys::process::shell_quote;
use toml::{Table, Value};

pub const CONFIG: &str = "/etc/greetd/config.toml";
pub const EXEC_ROOT: &str = "/usr";
pub const SESSION_DIRS: [&str; 2] = ["/usr/share/wayland-sessions", "/usr/share/xsessions"];
pub const COMPOSITOR: &str = "rot-wm";
pub const GREETER: &str = "rot-greeter";
pub const TUIGREET: &str = "tuigreet";
pub const HOST_FLAG: &str = "--greeter";
pub const DEFAULT_SESSION: &str = "rot-wm";
const SEARCH: [&str; 2] = ["/usr/bin", "/usr/local/bin"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    Time,

    Remember,

    RememberSession,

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Rot,
    Tuigreet,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Rot, Kind::Tuigreet];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Rot => "Rot greeter",
            Kind::Tuigreet => "tuigreet (text)",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Greeter {
    pub kind: Kind,
    pub time: bool,
    pub remember: bool,
    pub remember_session: bool,
    pub asterisks: bool,

    pub cmd: Option<String>,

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

    pub fn rot(session: Option<&str>) -> Greeter {
        Greeter {
            kind: Kind::Rot,
            cmd: session.map(str::to_string),
            ..Greeter::default()
        }
    }

    pub fn tuigreet(session: Option<&str>) -> Greeter {
        Greeter {
            kind: Kind::Tuigreet,
            time: true,
            remember: true,
            remember_session: true,
            asterisks: true,
            cmd: session.map(str::to_string),
            ..Greeter::default()
        }
    }

    pub fn into_kind(self, kind: Kind) -> Greeter {
        match kind {
            _ if kind == self.kind => self,
            Kind::Rot => Greeter::rot(self.cmd.as_deref()),
            Kind::Tuigreet => Greeter::tuigreet(self.cmd.as_deref()),
        }
    }

    pub fn parse(command: &str) -> Result<Greeter, String> {
        let words = split_words(command)?;
        let program = words.first().map_or("", |w| {
            Path::new(w)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
        });
        match program {
            TUIGREET => Greeter::parse_tuigreet(words),
            COMPOSITOR => Greeter::parse_rot(words),
            _ => Err(format!(
                "The greeter is {program:?}, not {GREETER} or {TUIGREET}. Edit {CONFIG} by hand."
            )),
        }
    }

    fn parse_rot(words: Vec<String>) -> Result<Greeter, String> {
        let mut it = words.into_iter().skip(1);
        let hosted = it.next().as_deref() == Some(HOST_FLAG)
            && it.next().is_some_and(|w| program_name(&w) == GREETER);
        if !hosted {
            return Err(format!(
                "{COMPOSITOR} does not start {GREETER} here. Edit {CONFIG} by hand."
            ));
        }
        let mut g = Greeter::rot(None);
        while let Some(w) = it.next() {
            match w.as_str() {
                "--session" => match it.next() {
                    Some(v) => g.cmd = Some(v),
                    None => return Err("--session needs a command".into()),
                },
                _ => g.rest.push(w),
            }
        }
        Ok(g)
    }

    fn parse_tuigreet(words: Vec<String>) -> Result<Greeter, String> {
        let mut g = Greeter {
            kind: Kind::Tuigreet,
            ..Greeter::default()
        };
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

    pub fn render(&self) -> String {
        match self.kind {
            Kind::Rot => {
                let mut w = vec![COMPOSITOR.to_string(), HOST_FLAG.into(), GREETER.into()];
                w.extend(self.rest.iter().map(|a| shell_quote(a)));
                if let Some(c) = &self.cmd {
                    w.push("--session".into());
                    w.push(shell_quote(c));
                }
                w.join(" ")
            }
            Kind::Tuigreet => {
                let mut w = vec![TUIGREET.to_string()];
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
    }

    pub fn programs(&self) -> Vec<String> {
        let session = self
            .cmd
            .as_deref()
            .and_then(|c| split_words(c).ok())
            .and_then(|w| w.into_iter().next());
        let own: &[&str] = match self.kind {
            Kind::Rot => &[COMPOSITOR, GREETER],
            Kind::Tuigreet => &[TUIGREET],
        };
        own.iter().map(|p| p.to_string()).chain(session).collect()
    }
}

fn program_name(w: &str) -> &str {
    Path::new(w)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub name: String,

    pub command: String,
    pub x11: bool,
}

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

pub fn session_dirs() -> Vec<PathBuf> {
    SESSION_DIRS.iter().map(PathBuf::from).collect()
}

pub fn with_command(text: &str, g: &Greeter) -> Result<Table, String> {
    let mut t: Table = toml::from_str(text).map_err(|e| format!("{CONFIG}: {}", e.message()))?;
    t.get_mut("default_session")
        .and_then(Value::as_table_mut)
        .ok_or("no [default_session]")?
        .insert("command".into(), Value::String(g.render()));
    Ok(t)
}

pub fn command_of(t: &Table) -> Option<&str> {
    t.get("default_session")?
        .as_table()?
        .get("command")?
        .as_str()
}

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
    let first = split_words(command)?
        .into_iter()
        .next()
        .ok_or("the greeter command is empty")?;
    check_executable(&first)?;
    if g.kind == Kind::Rot {
        check_executable(GREETER)?;
    }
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

fn check_executable(program: &str) -> Result<(), String> {
    let found = if program.contains('/') {
        Some(PathBuf::from(program))
    } else {
        SEARCH
            .iter()
            .map(|d| Path::new(d).join(program))
            .find(|p| p.is_file())
    };
    let real = found
        .and_then(|p| std::fs::canonicalize(p).ok())
        .ok_or_else(|| format!("the greeter {program:?} is not installed"))?;
    let runnable =
        std::fs::metadata(&real).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if real.starts_with(EXEC_ROOT) && runnable {
        Ok(())
    } else {
        Err(format!(
            "the greeter must be an executable file under {EXEC_ROOT}, not {}",
            real.display()
        ))
    }
}
