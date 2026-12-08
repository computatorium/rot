//! Running Nix for the `rot` subcommands and reading its diagnostics.

use std::ffi::OsStr;

use anyhow::{Result, anyhow, bail};
use serde::de::DeserializeOwned;

use crate::common::process::{Cmd, Finished};

use super::Ctx;
use super::util::{Cancelled, warn};

/// `nix` with the flake commands enabled, whatever nix.conf says.
pub fn cmd() -> Result<Cmd> {
    Ok(Cmd::tool("nix")?.args(["--extra-experimental-features", "nix-command flakes"]))
}

/// `nix eval --json <installable> --apply <apply> <extra>`, decoded. It
/// runs offline, and online only when an input is not in the store yet.
/// Lix's warnings are passed on; a failure carries its final error message.
pub fn eval_json<T: DeserializeOwned>(
    ctx: &Ctx,
    installable: &str,
    apply: &str,
    extra: &[&OsStr],
    what: &str,
) -> Result<T> {
    let cmd = cmd()?
        .args(["eval", "--json"])
        .arg(installable)
        .arg("--apply")
        .arg(apply)
        .args(["--no-update-lock-file", "--no-write-lock-file"])
        .args(extra);
    let out = offline_first(ctx, &cmd)?;
    let stderr = strip_ansi(&out.stderr_str());
    if !out.success() {
        let excerpt = error_excerpt(&stderr);
        if excerpt.is_empty() {
            bail!("{what} failed");
        }
        bail!("{what} failed:\n{excerpt}");
    }
    for w in eval_warnings(&stderr) {
        warn(w);
    }
    serde_json::from_slice(&out.stdout)
        .map_err(|e| anyhow!("{what}: unexpected output from nix eval: {e}"))
}

/// Run a Nix command with `--offline`, and again without it only when an
/// input is not in the store yet.
pub fn offline_first(ctx: &Ctx, cmd: &Cmd) -> Result<Finished> {
    let run = |cmd: Cmd| -> Result<Finished> {
        let out = cmd.own_process_group().capture(&ctx.cancel)?;
        if out.cancelled || ctx.cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        Ok(out)
    };
    let out = run(cmd.clone().arg("--offline"))?;
    if !out.success() && needs_network(&out.stderr_str()) {
        return run(cmd.clone());
    }
    Ok(out)
}

/// Remove terminal escape sequences (Nixpkgs warnings carry colour codes).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'[') {
            chars.next();
            for n in chars.by_ref() {
                if ('@'..='~').contains(&n) {
                    break;
                }
            }
        } else {
            chars.next();
        }
    }
    out
}

/// Warnings from `lib.warn` (`trace: evaluation warning: …` on Lix).
pub fn eval_warnings(stderr: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in stderr.lines() {
        let found = ["evaluation warning:", "trace: warning:"]
            .iter()
            .find_map(|m| line.find(m).map(|i| line[i + m.len()..].trim()));
        if let Some(w) = found
            && !w.is_empty()
            && !out.iter().any(|x| x == w)
        {
            out.push(w.to_string());
        }
    }
    out
}

pub fn needs_network(stderr: &str) -> bool {
    let s = stderr.to_ascii_lowercase();
    [
        "unable to download",
        "could not resolve host",
        "couldn't resolve host",
        "failed to connect",
        "network is unreachable",
        "connection refused",
    ]
    .iter()
    .any(|m| s.contains(m))
}

/// The final error of Lix's output: from the last line starting with
/// `error:` to the end, with the common indentation removed. Includes the
/// message, its location and, for NixOS assertions, the `Failed
/// assertions:` list.
pub fn error_excerpt(stderr: &str) -> String {
    const MAX_LINES: usize = 24;
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .filter(|l| !l.contains("--show-trace") && !l.contains("evaluation warning:"))
        .collect();
    let Some(start) = lines
        .iter()
        .rposition(|l| l.trim_start().starts_with("error:"))
    else {
        return lines
            .iter()
            .rev()
            .take(MAX_LINES)
            .rev()
            .map(|l| l.trim())
            .collect::<Vec<_>>()
            .join("\n");
    };
    let mut tail: Vec<&str> = lines[start..].to_vec();
    if tail.first().is_some_and(|l| l.trim() == "error:") && tail.len() > 1 {
        tail.remove(0);
    }
    let indent = tail
        .iter()
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let mut out: Vec<String> = tail
        .iter()
        .map(|l| l.get(indent..).unwrap_or(l.trim_start()).to_string())
        .collect();
    if out.len() > MAX_LINES {
        let more = out.len() - MAX_LINES;
        out.truncate(MAX_LINES);
        out.push(format!(
            "… {more} more line(s); `rot build` shows everything"
        ));
    }
    out.join("\n")
}
