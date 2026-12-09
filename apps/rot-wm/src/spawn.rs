//! Starting session programs.
//!
//! Programs are resolved to an absolute path (`rot_sys::tools::find`:
//! `ROT_TOOLS_PATH`, then `PATH`) and started with an argument vector —
//! never through a shell. Each child gets its own session (`setsid`), an
//! unblocked signal mask (the compositor blocks the signals it handles via
//! signalfd, and masks are inherited), stdin from /dev/null and the
//! session environment. Children are reaped on SIGCHLD ([`reap`]).

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use tracing::{info, warn};

/// Spawn `argv` with `env` added to our environment.
pub fn spawn(argv: &[String], env: &[(String, String)]) {
    let Some((prog, args)) = argv.split_first() else {
        return;
    };
    let Some(path) = rot_sys::tools::find(prog) else {
        warn!(program = %prog, "spawn: program not found in PATH");
        return;
    };
    let mut cmd = Command::new(&path);
    cmd.args(args).stdin(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    // SAFETY: the closure runs in the forked child before exec and only
    // calls async-signal-safe functions (sigemptyset, sigprocmask, setsid).
    unsafe {
        cmd.pre_exec(|| {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        // The Child handle is dropped; the process is reaped by `reap`.
        Ok(child) => info!(pid = child.id(), program = %path.display(), "spawned"),
        Err(e) => warn!(program = %path.display(), error = %e, "spawn failed"),
    }
}

/// Reap every exited child (called on SIGCHLD). Never blocks.
pub fn reap() {
    loop {
        let mut status = 0;
        // SAFETY: waitpid with WNOHANG and a valid status pointer.
        let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
        if pid <= 0 {
            break;
        }
    }
}

/// Make the session environment visible to the systemd user manager and
/// D-Bus activation, so portals and activated services reach this
/// compositor. Best effort; both tools are optional.
pub fn import_environment(env: &[(String, String)]) {
    let names: Vec<String> = env.iter().map(|(k, _)| k.clone()).collect();
    let mut sd = vec![
        "systemctl".to_string(),
        "--user".into(),
        "import-environment".into(),
    ];
    sd.extend(names.iter().cloned());
    let mut dbus = vec![
        "dbus-update-activation-environment".to_string(),
        "--systemd".into(),
    ];
    dbus.extend(names);
    for argv in [sd, dbus] {
        if rot_sys::tools::find(&argv[0]).is_some() {
            spawn(&argv, env);
        }
    }
}

/// Environment for a nested or real session.
pub fn session_env(
    wayland_display: &str,
    ipc_sock: Option<&std::path::Path>,
) -> Vec<(String, String)> {
    let mut env = vec![
        ("WAYLAND_DISPLAY".to_string(), wayland_display.to_string()),
        ("XDG_CURRENT_DESKTOP".into(), "rot".into()),
        ("XDG_SESSION_DESKTOP".into(), "rot".into()),
        ("XDG_SESSION_TYPE".into(), "wayland".into()),
    ];
    if let Some(p) = ipc_sock {
        env.push((
            "ROT_WM_SOCK".into(),
            OsString::from(p).to_string_lossy().into_owned(),
        ));
    }
    env
}
