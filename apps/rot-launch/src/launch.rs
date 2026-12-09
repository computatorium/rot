//! Starting the chosen application.
//!
//! Inside a Rot session (`ROT_WM_SOCK` set) the compositor starts it
//! (`spawn` action over IPC), so the session environment and rot-wm's
//! argument rules apply and the process is not our child. Otherwise — or
//! when the entry needs a working directory — it is started here: resolved
//! to an absolute path, argument vector (never a shell), own session,
//! clean signal mask, stdio on /dev/null.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use rot_desktop::Entry;

/// The argument vector to run, with the terminal wrapper if needed.
pub fn command(e: &Entry, terminal: &[String]) -> Vec<String> {
    let argv = e.command(&[]).swap_remove(0);
    if e.terminal {
        let mut v = terminal.to_vec();
        v.push("-e".into());
        v.extend(argv);
        v
    } else {
        argv
    }
}

/// Quote one word for rot-wm's action parser (single quotes; `'` as `'\''`).
pub fn quote(w: &str) -> String {
    format!("'{}'", w.replace('\'', "'\\''"))
}

/// The IPC request line for `argv`.
pub fn ipc_request(argv: &[String]) -> String {
    let words: Vec<String> = argv.iter().map(|a| quote(a)).collect();
    let action = format!("spawn {}", words.join(" "));
    serde_json::json!({"v": 1, "request": "action", "action": action}).to_string()
}

pub fn launch(argv: &[String], cwd: Option<&str>) -> Result<()> {
    if argv.is_empty() {
        bail!("nothing to run");
    }
    if cwd.is_none()
        && let Some(sock) = std::env::var_os("ROT_WM_SOCK")
    {
        match via_wm(&sock, argv) {
            Ok(()) => return Ok(()),
            Err(e) if e.downcast_ref::<std::io::Error>().is_some() => {
                // Socket unusable: start it ourselves.
            }
            Err(e) => return Err(e),
        }
    }
    spawn_detached(argv, cwd)
}

fn via_wm(sock: &std::ffi::OsStr, argv: &[String]) -> Result<()> {
    let mut s = UnixStream::connect(sock)?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    s.write_all(ipc_request(argv).as_bytes())?;
    s.write_all(b"\n")?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line)?;
    let v: serde_json::Value = serde_json::from_str(&line)
        .map_err(|e| anyhow::anyhow!("rot-wm sent an unreadable reply: {e}"))?;
    if v.get("ok") == Some(&serde_json::Value::Bool(true)) {
        return Ok(());
    }
    let msg = v.get("error").and_then(|e| e.as_str()).unwrap_or("refused");
    bail!("rot-wm could not start {}: {msg}", argv[0])
}

fn spawn_detached(argv: &[String], cwd: Option<&str>) -> Result<()> {
    let prog = rot_sys::tools::find(&argv[0])
        .with_context(|| format!("{} is not installed (not found in PATH)", argv[0]))?;
    let mut cmd = Command::new(&prog);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    // SAFETY: runs in the forked child before exec; only async-signal-safe
    // calls (sigemptyset, sigprocmask, setsid).
    unsafe {
        cmd.pre_exec(|| {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn()
        .with_context(|| format!("starting {}", prog.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_survives_rot_wm_word_splitting() {
        assert_eq!(quote("it's"), "'it'\\''s'");
        let r = ipc_request(&["foot".into(), "-e".into(), "sh -c 'x'".into()]);
        let v: serde_json::Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v["v"], 1);
        assert_eq!(v["request"], "action");
        assert_eq!(v["action"], "spawn 'foot' '-e' 'sh -c '\\''x'\\'''");
    }

    #[test]
    fn terminal_entries_are_wrapped() {
        let e = Entry {
            id: "htop.desktop".into(),
            name: "htop".into(),
            generic_name: None,
            keywords: vec![],
            mime_types: vec![],
            exec: vec!["htop".into(), "-d".into(), "5".into()],
            icon: None,
            file: String::new(),
            terminal: true,
            path: None,
        };
        assert_eq!(
            command(&e, &["foot".into()]),
            ["foot", "-e", "htop", "-d", "5"]
        );
    }
}
