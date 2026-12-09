use anyhow::{Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Elevation, shell_quote};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Step {
    pub what: String,

    pub argv: Vec<String>,

    pub root: bool,

    pub interactive: bool,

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

    pub fn root(mut self) -> Step {
        self.root = true;
        self
    }

    pub fn interactive(mut self) -> Step {
        self.interactive = true;
        self
    }

    pub fn pacman(what: &str, argv: Vec<String>) -> Step {
        Step {
            yes_flag: Some("--noconfirm"),
            ..Step::new(what, argv).root().interactive()
        }
    }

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

    pub fn display(&self, yes: bool) -> String {
        let mut parts = Vec::new();
        if self.root && !rot_sys::tools::is_root() {
            parts.push("sudo".to_string());
        }
        parts.extend(self.argv_for(yes).iter().map(|a| shell_quote(a)));
        parts.join(" ")
    }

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
