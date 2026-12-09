use std::io::{BufRead, IsTerminal, Write};
use std::process::ExitCode;

use anyhow::Result;

#[derive(Debug)]
pub struct Usage(pub String);

#[derive(Debug)]
pub struct Diagnosed(pub String);

macro_rules! message_error {
    ($t:ty) => {
        impl std::fmt::Display for $t {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl std::error::Error for $t {}
    };
}
message_error!(Usage);
message_error!(Diagnosed);

#[macro_export]
macro_rules! usage {
    ($($t:tt)*) => {
        return Err(::anyhow::Error::new($crate::cli::Usage(format!($($t)*))))
    };
}

#[macro_export]
macro_rules! diagnosed {
    ($($t:tt)*) => {
        return Err(::anyhow::Error::new($crate::cli::Diagnosed(format!($($t)*))))
    };
}

pub fn exit_code(e: &anyhow::Error) -> u8 {
    if e.downcast_ref::<Usage>().is_some()
        || e.downcast_ref::<Diagnosed>().is_some()
        || e.downcast_ref::<crate::config::Invalid>().is_some()
    {
        2
    } else {
        1
    }
}

pub fn report(program: &str, e: &anyhow::Error) -> ExitCode {
    eprintln!("{program}: {e:#}");
    if e.downcast_ref::<Usage>().is_some() {
        eprintln!("Try '{program} --help' for more information.");
    }
    ExitCode::from(exit_code(e))
}

pub fn finish(program: &str, result: Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => report(program, &e),
    }
}

pub fn emit<T: serde::Serialize>(json: bool, value: &T, human: impl FnOnce(&T)) -> Result<()> {
    if json {
        let mut out = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut out, value)?;
        writeln!(out)?;
    } else {
        human(value);
    }
    Ok(())
}

pub fn terminal() -> bool {
    std::io::stdin().is_terminal()
}

fn read_line() -> Result<String> {
    let mut s = String::new();
    std::io::stdin().lock().read_line(&mut s)?;
    Ok(s)
}

pub fn confirm(question: &str, yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !terminal() {
        usage!("{question} — refusing without a terminal; pass --yes to proceed");
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    Ok(is_yes(&read_line()?))
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

pub fn confirm_word(word: &str, yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !terminal() {
        usage!("refusing without a terminal; pass --yes to proceed");
    }
    eprint!("Type `{word}` to continue: ");
    std::io::stderr().flush()?;
    Ok(read_line()?.trim() == word)
}

pub const DRY_RUN_DONE: &str = "Dry run: nothing was changed.";

pub const DECLINED: &str = "Nothing was changed.";

pub fn dry_run_done() {
    eprintln!("{DRY_RUN_DONE}");
}

pub fn declined() {
    eprintln!("{DECLINED}");
}

pub fn format_step(n: usize, of: usize, what: &str, command: &str) -> String {
    format!("[{n}/{of}] {what}\n      {command}")
}

pub fn preview<W: AsRef<str>, C: AsRef<str>>(steps: &[(W, C)]) {
    for (i, (what, command)) in steps.iter().enumerate() {
        eprintln!(
            "{}",
            format_step(i + 1, steps.len(), what.as_ref(), command.as_ref())
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage_err() -> anyhow::Error {
        anyhow::Error::new(Usage("bad".into()))
    }

    #[test]
    fn exit_codes_follow_the_error_class() {
        assert_eq!(exit_code(&anyhow::anyhow!("disk failed")), 1);
        assert_eq!(exit_code(&usage_err()), 2);
        assert_eq!(exit_code(&anyhow::Error::new(Diagnosed("found".into()))), 2);
        let invalid = crate::config::Invalid(Vec::new());
        assert_eq!(exit_code(&anyhow::Error::new(invalid)), 2);

        assert_eq!(exit_code(&usage_err().context("while running")), 2);
    }

    #[test]
    fn macros_build_the_right_classes() {
        fn u() -> Result<()> {
            usage!("bad {}", 1);
        }
        fn d() -> Result<()> {
            diagnosed!("found");
        }
        assert_eq!(u().map_err(|e| exit_code(&e)), Err(2));
        assert_eq!(d().map_err(|e| exit_code(&e)), Err(2));
    }

    #[test]
    fn only_y_and_yes_agree() {
        assert!(is_yes("y\n") && is_yes("YES\n"));
        assert!(!is_yes("\n") && !is_yes("yep") && !is_yes("n"));
    }

    #[test]
    fn steps_print_in_one_format() {
        assert_eq!(
            format_step(3, 12, "Install the boot loader", "bootctl install"),
            "[3/12] Install the boot loader\n      bootctl install"
        );
    }
}
