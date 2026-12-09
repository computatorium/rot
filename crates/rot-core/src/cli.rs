//! What every Rot command-line program does the same way: the error
//! classes and exit codes, the error line, JSON output, confirmation, and
//! the step preview with its two endings (docs/DESIGN.md, section 15).
//!
//! Exit status: 0 success, 1 the operation failed, 2 a usage error, invalid
//! configuration or a diagnosed problem.

use std::io::{BufRead, IsTerminal, Write};
use std::process::ExitCode;

use anyhow::Result;

/// A usage error: bad arguments, or a request that cannot be honoured as
/// given (no terminal and no `--yes`). Exit status 2, and the error line is
/// followed by a pointer to `--help`.
#[derive(Debug)]
pub struct Usage(pub String);

/// A diagnosed problem (`rot doctor` found errors, an invalid file).
/// Exit status 2, without the pointer to `--help`.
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

/// Return a [`Usage`] error (exit status 2) from a function that returns
/// `anyhow::Result`.
#[macro_export]
macro_rules! usage {
    ($($t:tt)*) => {
        return Err(::anyhow::Error::new($crate::cli::Usage(format!($($t)*))))
    };
}

/// Return a [`Diagnosed`] error (exit status 2).
#[macro_export]
macro_rules! diagnosed {
    ($($t:tt)*) => {
        return Err(::anyhow::Error::new($crate::cli::Diagnosed(format!($($t)*))))
    };
}

/// The exit status for an error.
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

/// Print the error as `<program>: <what failed>: <cause>` on stderr (plus
/// the `--help` pointer for usage errors) and return its exit status.
pub fn report(program: &str, e: &anyhow::Error) -> ExitCode {
    eprintln!("{program}: {e:#}");
    if e.downcast_ref::<Usage>().is_some() {
        eprintln!("Try '{program} --help' for more information.");
    }
    ExitCode::from(exit_code(e))
}

/// The tail of `main`: success, or the reported error's status.
pub fn finish(program: &str, result: Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => report(program, &e),
    }
}

/// Print `value` as one pretty JSON document on stdout, or through `human`.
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

/// Whether stdin is a terminal (so a question can be asked).
pub fn terminal() -> bool {
    std::io::stdin().is_terminal()
}

fn read_line() -> Result<String> {
    let mut s = String::new();
    std::io::stdin().lock().read_line(&mut s)?;
    Ok(s)
}

/// Ask a yes/no question on stderr (default no; only `y` and `yes` agree).
/// `yes` answers it in advance; with neither `yes` nor a terminal this is a
/// usage error, never a silent yes.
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

/// Ask for a typed confirmation word on stderr (for irreversible changes).
/// `yes` skips it. Returns `Ok(false)` when the word did not match.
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

/// The one ending of a dry run.
pub const DRY_RUN_DONE: &str = "Dry run: nothing was changed.";
/// The one ending of a declined confirmation.
pub const DECLINED: &str = "Nothing was changed.";

/// Print the dry-run ending (stderr).
pub fn dry_run_done() {
    eprintln!("{DRY_RUN_DONE}");
}

/// Print the decline ending (stderr).
pub fn declined() {
    eprintln!("{DECLINED}");
}

/// One step of a preview: `[n/N] what`, then the command indented.
pub fn format_step(n: usize, of: usize, what: &str, command: &str) -> String {
    format!("[{n}/{of}] {what}\n      {command}")
}

/// Preview steps, `(what, command)` each, on stderr.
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
        // Context added on the way up does not hide the class.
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
