//! Starting session programs.
//!
//! Programs are resolved to an absolute path (`rot_sys::tools::find`:
//! `ROT_TOOLS_PATH`, then `PATH`) and started with an argument vector —
//! never through a shell. Arguments get exactly two expansions
//! ([`expand_arg`]): a leading `~`/`~/` and braced `${NAME}` references.
//! Each child gets its own session (`setsid`), an unblocked signal mask
//! (the compositor blocks the signals it handles via signalfd, and masks
//! are inherited), stdin from /dev/null and the session environment.
//! Children are reaped on SIGCHLD (`rot_sys::process::reap_exited`).

use rot_sys::process::Cmd;
use tracing::{info, warn};

/// Where Rot ships its XDG config defaults (`rot-defaults`).
pub const ROT_XDG_DIR: &str = "/usr/share/rot/xdg";

/// Look up `name` in the session environment, then our own environment.
fn lookup(env: &[(String, String)], name: &str) -> Option<String> {
    env.iter()
        .rev()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var(name).ok())
}

/// Value of `${name}` with the XDG base-directory fallbacks.
fn var_value(env: &[(String, String)], name: &str) -> Option<String> {
    let v = lookup(env, name).filter(|v| !v.is_empty());
    if v.is_some() {
        return v;
    }
    let home = lookup(env, "HOME")?;
    match name {
        "XDG_STATE_HOME" => Some(format!("{home}/.local/state")),
        "XDG_CONFIG_HOME" => Some(format!("{home}/.config")),
        "XDG_DATA_HOME" => Some(format!("{home}/.local/share")),
        "XDG_CACHE_HOME" => Some(format!("{home}/.cache")),
        _ => None,
    }
}

fn is_var_name(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_uppercase() || f == '_')
        && c.all(|x| x.is_ascii_uppercase() || x.is_ascii_digit() || x == '_')
}

/// Expand one argument: a leading `~` (alone or before `/`) becomes
/// `$HOME`; `${NAME}` (NAME = `[A-Z_][A-Z0-9_]*`) becomes its value from
/// the session environment ("" and a warning if unset). Nothing else: no
/// `$NAME`, no globbing, no command substitution, no word splitting.
pub fn expand_arg(arg: &str, env: &[(String, String)]) -> String {
    let mut out = String::with_capacity(arg.len());
    let mut rest = arg;
    if (rest == "~" || rest.starts_with("~/"))
        && let Some(home) = lookup(env, "HOME")
    {
        out.push_str(&home);
        rest = &rest[1..];
    }
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        match after.find('}') {
            Some(j) if is_var_name(&after[..j]) => {
                let name = &after[..j];
                match var_value(env, name) {
                    Some(v) => out.push_str(&v),
                    None => warn!(variable = name, "spawn: undefined variable expands to \"\""),
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push_str("${");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Spawn `argv` with `env` added to our environment. Returns the pid.
pub fn spawn(argv: &[String], env: &[(String, String)]) -> Option<u32> {
    let argv: Vec<String> = argv.iter().map(|a| expand_arg(a, env)).collect();
    let (prog, args) = argv.split_first()?;
    let Some(path) = rot_sys::tools::find(prog) else {
        warn!(program = %prog, "spawn: program not found in PATH");
        return None;
    };
    let mut cmd = Cmd::path(&path).args(args);
    for (k, v) in env {
        cmd = cmd.env(k, v);
    }
    match cmd.detach() {
        // The program is not our child: it is re-parented at once.
        Ok(pid) => {
            info!(pid, program = %path.display(), "spawned");
            Some(pid)
        }
        Err(e) => {
            warn!(program = %path.display(), error = %format!("{e:#}"), "spawn failed");
            None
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
        if let Some(prog) = argv.first()
            && rot_sys::tools::find(prog).is_some()
        {
            spawn(&argv, env);
        }
    }
}

/// `dir` first in a colon list (default `/etc/xdg`), without duplicates.
pub fn prepend_dir(existing: Option<&str>, dir: &str) -> String {
    let existing = existing.filter(|s| !s.is_empty()).unwrap_or("/etc/xdg");
    let mut parts = vec![dir];
    parts.extend(existing.split(':').filter(|p| !p.is_empty() && *p != dir));
    parts.join(":")
}

/// Inputs of [`session_env`] (all from the compositor, none from guesses).
pub struct EnvInputs<'a> {
    pub wayland_display: &'a str,
    pub ipc_sock: Option<&'a std::path::Path>,
    /// Our own `XDG_CONFIG_DIRS`, if set.
    pub xdg_config_dirs: Option<&'a str>,
    pub cursor_theme: &'a str,
    pub cursor_size: u32,
    /// XWayland display number once it is ready.
    pub x_display: Option<u32>,
}

/// Environment every child (and the systemd user manager) gets.
pub fn session_env(i: &EnvInputs<'_>) -> Vec<(String, String)> {
    let mut env = vec![
        ("WAYLAND_DISPLAY".to_string(), i.wayland_display.to_string()),
        ("XDG_CURRENT_DESKTOP".into(), "rot".into()),
        ("XDG_SESSION_DESKTOP".into(), "rot".into()),
        ("XDG_SESSION_TYPE".into(), "wayland".into()),
        (
            "XDG_CONFIG_DIRS".into(),
            prepend_dir(i.xdg_config_dirs, ROT_XDG_DIR),
        ),
        ("XCURSOR_THEME".into(), i.cursor_theme.to_string()),
        ("XCURSOR_SIZE".into(), i.cursor_size.to_string()),
    ];
    if let Some(p) = i.ipc_sock {
        env.push(("ROT_WM_SOCK".into(), p.to_string_lossy().into_owned()));
    }
    if let Some(d) = i.x_display {
        env.push(("DISPLAY".into(), format!(":{d}")));
    }
    env
}

