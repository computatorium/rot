use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use rot_sys::process::shell_quote;
use toml::{Table, Value};

pub const CONFIG: &str = "/etc/greetd/config.toml";
pub const EXEC_ROOT: &str = "/usr";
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Greeter {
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
    check_executable(command)?;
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

fn check_executable(command: &str) -> Result<(), String> {
    let program = split_words(command)?
        .into_iter()
        .next()
        .ok_or("the greeter command is empty")?;
    let found = if program.contains('/') {
        Some(std::path::PathBuf::from(&program))
    } else {
        SEARCH
            .iter()
            .map(|d| Path::new(d).join(&program))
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
