//! A command Rot proposes to run on the user's behalf: shown exactly as it
//! will run, confirmed, then executed on the terminal. Repairs, boot
//! settings, snapshots and backups are lists of these, so every front end
//! (CLI, Settings) previews the same argument vectors.

use anyhow::{Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Elevation, shell_quote};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Step {
    /// What it does, in a few words ("Remove the stale lock").
    pub what: String,
    /// Program name (resolved through `rot_sys::tools`) and arguments.
    pub argv: Vec<String>,
    /// Runs as root (through sudo unless already root).
    pub root: bool,
    /// Talks to the user on the terminal (pacdiff, pacman's own prompt).
    pub interactive: bool,
    /// Option that answers the program's own prompt, added after the
    /// program name when the user already confirmed (`--noconfirm`).
    #[serde(skip)]
    pub yes_flag: Option<&'static str>,
}

impl Step {
    pub fn new<S: Into<String>>(what: &str, argv: impl IntoIterator<Item = S>) -> Step {
        Step {
            what: what.to_string(),
            argv: argv.into_iter().map(Into::into).collect(),
            root: false,
            interactive: false,
            yes_flag: None,
        }
    }

    /// Needs root.
    pub fn root(mut self) -> Step {
        self.root = true;
        self
    }

    /// Needs the terminal.
    pub fn interactive(mut self) -> Step {
        self.interactive = true;
        self
    }

    /// A pacman transaction: interactive unless confirmed (`--noconfirm`).
    pub fn pacman(what: &str, argv: Vec<String>) -> Step {
        Step {
            yes_flag: Some("--noconfirm"),
            ..Step::new(what, argv).root().interactive()
        }
    }

    /// Whether running it needs a terminal: interactive programs do,
    /// unless confirmed in advance and able to take that answer.
    pub fn needs_terminal(&self, yes: bool) -> bool {
        self.interactive && !(yes && self.yes_flag.is_some())
    }

    fn argv_for(&self, yes: bool) -> Vec<String> {
        let mut a = self.argv.clone();
        if let (true, Some(f)) = (yes, self.yes_flag)
            && !a.is_empty()
        {
            a.insert(1, f.to_string());
        }
        a
    }

    /// Exactly what will run, as a shell would show it.
    pub fn display(&self, yes: bool) -> String {
        let mut parts = Vec::new();
        if self.root && !rot_sys::tools::is_root() {
            parts.push("sudo".to_string());
        }
        parts.extend(self.argv_for(yes).iter().map(|a| shell_quote(a)));
        parts.join(" ")
    }

    /// Run with the terminal attached. `yes`: the user confirmed already.
    pub fn run(&self, yes: bool) -> Result<()> {
        let argv = self.argv_for(yes);
        let Some((prog, args)) = argv.split_first() else {
            bail!("empty command");
        };
        let mut c = Cmd::tool(prog)?.args(args).interactive();
        if self.root {
            c = c.elevate(Elevation::Sudo { interactive: true });
        }
        let status = c.run_attached(&CancelToken::new())?;
        if !status.success() {
            bail!(
                "`{}` failed ({})",
                self.display(yes),
                rot_sys::process::describe_status(status)
            );
        }
        Ok(())
    }

    /// Run without a terminal and capture the output (non-interactive
    /// steps only; sudo must not need a password).
    pub fn capture(&self) -> Result<String> {
        let Some((prog, args)) = self.argv.split_first() else {
            bail!("empty command");
        };
        let mut c = Cmd::tool(prog)?.args(args).env("LC_ALL", "C");
        if self.root {
            c = c.elevate(Elevation::Sudo { interactive: false });
        }
        let f = c.capture(&CancelToken::new())?;
        if !f.success() {
            bail!(f.describe_failure(&self.display(false)));
        }
        Ok(f.stdout_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_confirmation_flag() {
        let s = Step::pacman(
            "Install",
            vec!["pacman".into(), "-S".into(), "--".into(), "a b".into()],
        );
        let sudo = if rot_sys::tools::is_root() {
            ""
        } else {
            "sudo "
        };
        assert_eq!(s.display(false), format!("{sudo}pacman -S -- 'a b'"));
        assert_eq!(
            s.display(true),
            format!("{sudo}pacman --noconfirm -S -- 'a b'")
        );
        let plain = Step::new("List", ["snapper", "list"]);
        assert_eq!(plain.display(true), "snapper list");
        assert!(Step::new("x", Vec::<String>::new()).run(false).is_err());
    }
}
