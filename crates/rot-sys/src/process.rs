//! Argument-vector process spawning.
//!
//! Every external program runs through [`Cmd`]: resolved by absolute path
//! ([`crate::tools`]), never via a shell, with secrets only on stdin.
//! [`Cmd::display`] is safe to log: arguments never carry secrets by
//! construction, and environment values are not shown.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;

use anyhow::{Context, Result, bail};

use crate::cancel::CancelToken;
use crate::secret::Secret;
use crate::tools;

/// How a command gains root privileges, if it needs them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elevation {
    /// Run as the current user.
    None,
    /// Run through `sudo`; `interactive` allows a password prompt on the
    /// terminal (CLI), otherwise `sudo -n` fails instead of prompting (TUI).
    Sudo { interactive: bool },
}

/// Which stream a captured output line came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// Outcome of a finished command.
#[derive(Debug)]
pub struct Finished {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub cancelled: bool,
}

impl Finished {
    pub fn success(&self) -> bool {
        self.status.success() && !self.cancelled
    }

    pub fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_str(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    /// Human description of a failure, including the last stderr lines.
    pub fn describe_failure(&self, what: &str) -> String {
        let tail: Vec<&str> = std::str::from_utf8(&self.stderr)
            .unwrap_or("")
            .lines()
            .rev()
            .filter(|l| !l.trim().is_empty())
            .take(12)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let status = describe_status(self.status);
        if self.cancelled {
            format!("{what} was cancelled")
        } else if tail.is_empty() {
            format!("{what} failed ({status})")
        } else {
            format!("{what} failed ({status}):\n{}", tail.join("\n"))
        }
    }
}

pub fn describe_status(status: ExitStatus) -> String {
    if let Some(code) = status.code() {
        format!("exit status {code}")
    } else if let Some(sig) = status.signal() {
        format!("terminated by signal {sig}")
    } else {
        "unknown status".to_string()
    }
}

/// A command to run.
#[derive(Clone, Debug)]
pub struct Cmd {
    program: PathBuf,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    cwd: Option<PathBuf>,
    stdin: Option<Secret>,
    stdin_plain: Option<Vec<u8>>,
    elevation: Elevation,
    own_group: bool,
    inherit_stdio: bool,
}

impl Cmd {
    /// A command for a packaged tool, resolved with [`tools::require`].
    pub fn tool(name: &str) -> Result<Self> {
        Ok(Self::path(tools::require(name)?))
    }

    /// A command for an explicit executable path.
    pub fn path(program: impl Into<PathBuf>) -> Self {
        Cmd {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
            cwd: None,
            stdin: None,
            stdin_plain: None,
            elevation: Elevation::None,
            own_group: false,
            inherit_stdio: false,
        }
    }

    pub fn arg(mut self, a: impl AsRef<OsStr>) -> Self {
        self.args.push(a.as_ref().to_os_string());
        self
    }

    pub fn args<I, S>(mut self, it: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(it.into_iter().map(|a| a.as_ref().to_os_string()));
        self
    }

    pub fn env(mut self, k: impl AsRef<OsStr>, v: impl AsRef<OsStr>) -> Self {
        self.env
            .push((k.as_ref().to_os_string(), v.as_ref().to_os_string()));
        self
    }

    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    /// Feed a secret on stdin (followed by nothing else). The secret is
    /// never placed in arguments or the environment.
    pub fn stdin_secret(mut self, s: Secret) -> Self {
        self.stdin = Some(s);
        self
    }

    /// Feed non-secret bytes on stdin.
    pub fn stdin_bytes(mut self, b: impl Into<Vec<u8>>) -> Self {
        self.stdin_plain = Some(b.into());
        self
    }

    pub fn elevate(mut self, e: Elevation) -> Self {
        self.elevation = e;
        self
    }

    /// Run in a new process group so cancellation can signal the whole
    /// tree. Use for children that never need the controlling terminal.
    pub fn own_process_group(mut self) -> Self {
        self.own_group = true;
        self
    }

    /// Let the child use this process's terminal directly (editors,
    /// interactive sudo, nmtui, a shell).
    pub fn interactive(mut self) -> Self {
        self.inherit_stdio = true;
        self
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Loggable rendering of the argument vector. Environment values and
    /// stdin are never shown.
    pub fn display(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Elevation::Sudo { .. } = self.elevation
            && !tools::is_root()
        {
            parts.push("sudo".into());
        }
        let prog = self
            .program
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.program.display().to_string());
        parts.push(prog);
        for a in &self.args {
            parts.push(shell_quote(&a.to_string_lossy()));
        }
        parts.join(" ")
    }

    fn build(&self) -> Command {
        let elevate = matches!(self.elevation, Elevation::Sudo { .. }) && !tools::is_root();
        let mut c = if elevate {
            let mut c = Command::new(tools::sudo());
            if let Elevation::Sudo { interactive: false } = self.elevation {
                c.arg("-n");
            }
            c.arg("--");
            // sudo resets the environment; explicit variables travel as
            // `env VAR=value program ...` in the argument vector.
            if !self.env.is_empty() {
                let env_prog = tools::find("env").unwrap_or_else(|| PathBuf::from("/usr/bin/env"));
                c.arg(env_prog);
                for (k, v) in &self.env {
                    let mut kv = k.clone();
                    kv.push("=");
                    kv.push(v);
                    c.arg(kv);
                }
            }
            c.arg(&self.program);
            c.args(&self.args);
            c
        } else {
            let mut c = Command::new(&self.program);
            c.args(&self.args);
            for (k, v) in &self.env {
                c.env(k, v);
            }
            c
        };
        if let Some(d) = &self.cwd {
            c.current_dir(d);
        }
        if self.own_group {
            c.process_group(0);
        }
        c
    }

    /// Run with the terminal attached; used for editors, interactive
    /// shells and commands whose own output is the progress display.
    pub fn run_attached(&self, cancel: &CancelToken) -> Result<ExitStatus> {
        let mut c = self.build();
        if self.stdin.is_some() || self.stdin_plain.is_some() {
            c.stdin(Stdio::piped());
        }
        let mut child = c
            .spawn()
            .with_context(|| format!("could not start {}", self.program.display()))?;
        self.feed_stdin(&mut child)?;
        let pgid = self.own_group.then(|| child.id() as i32);
        if let Some(p) = pgid {
            cancel.register_group(p);
        }
        let status = child.wait();
        if let Some(p) = pgid {
            cancel.unregister_group(p);
        }
        Ok(status?)
    }

    /// Run and capture all output. Suitable for short queries.
    pub fn capture(&self, cancel: &CancelToken) -> Result<Finished> {
        self.stream(cancel, |_, _| {})
    }

    /// Run, calling `on_line` for each output line as it arrives (stdout
    /// and stderr interleaved by arrival), and also capture both streams.
    pub fn stream<F>(&self, cancel: &CancelToken, mut on_line: F) -> Result<Finished>
    where
        F: FnMut(Stream, &str),
    {
        if cancel.is_cancelled() {
            bail!("cancelled before starting {}", self.display());
        }
        let mut c = self.build();
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        if self.inherit_stdio {
            c.stdin(Stdio::inherit());
        } else if self.stdin.is_some() || self.stdin_plain.is_some() {
            c.stdin(Stdio::piped());
        } else {
            c.stdin(Stdio::null());
        }
        let mut child = c
            .spawn()
            .with_context(|| format!("could not start {}", self.program.display()))?;
        let pgid = self.own_group.then(|| child.id() as i32);
        if let Some(p) = pgid {
            cancel.register_group(p);
        }
        self.feed_stdin(&mut child)?;

        let (tx, rx) = mpsc::channel::<(Stream, Vec<u8>)>();
        let readers: Vec<_> = [
            (
                Stream::Stdout,
                child
                    .stdout
                    .take()
                    .map(|s| Box::new(s) as Box<dyn Read + Send>),
            ),
            (
                Stream::Stderr,
                child
                    .stderr
                    .take()
                    .map(|s| Box::new(s) as Box<dyn Read + Send>),
            ),
        ]
        .into_iter()
        .filter_map(|(kind, r)| r.map(|r| (kind, r)))
        .map(|(kind, r)| {
            let tx = tx.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(r);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match reader.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if tx.send((kind, buf.clone())).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
        })
        .collect();
        drop(tx);

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // Blocks until both pipes close; no polling.
        for (kind, chunk) in rx {
            let line = String::from_utf8_lossy(&chunk);
            on_line(kind, line.trim_end_matches(['\n', '\r']));
            match kind {
                Stream::Stdout => stdout.extend_from_slice(&chunk),
                Stream::Stderr => stderr.extend_from_slice(&chunk),
            }
        }
        for r in readers {
            let _ = r.join();
        }
        let status = child.wait()?;
        if let Some(p) = pgid {
            cancel.unregister_group(p);
        }
        Ok(Finished {
            status,
            stdout,
            stderr,
            cancelled: cancel.is_cancelled(),
        })
    }

    /// Run, capture, and turn a non-zero exit into an error.
    pub fn run_checked(&self, cancel: &CancelToken, what: &str) -> Result<Finished> {
        let f = self.capture(cancel)?;
        if !f.success() {
            bail!(f.describe_failure(what));
        }
        Ok(f)
    }

    fn feed_stdin(&self, child: &mut std::process::Child) -> Result<()> {
        let data: Option<Vec<u8>> = match (&self.stdin, &self.stdin_plain) {
            (Some(s), _) => Some(s.expose().as_bytes().to_vec()),
            (None, Some(b)) => Some(b.clone()),
            (None, None) => None,
        };
        if let (Some(mut data), Some(mut stdin)) = (data, child.stdin.take()) {
            let r = stdin.write_all(&data);
            for b in data.iter_mut() {
                // SAFETY: plain byte overwrite of an owned buffer.
                unsafe { std::ptr::write_volatile(b, 0) };
            }
            r.context("writing to child stdin")?;
            // stdin dropped here, closing the pipe.
        }
        Ok(())
    }
}

/// Start a program that outlives the caller (an application the user
/// launched): resolved to an absolute path with [`tools::find`], argument
/// vector only (never a shell), standard streams on `/dev/null`, in its own
/// session with an empty signal mask and every signal at its default
/// disposition. Returns its pid once it has `exec`ed; a missing program or
/// a failed `exec` is an error.
///
/// Double fork: the direct child forks the program and exits at once; it is
/// reaped here before returning, and the program is re-parented to the
/// session's subreaper or init. No zombie is left and no reaper thread
/// exists. The one spawn that does not go through [`Cmd`], which always
/// waits for its children.
pub fn spawn_detached(argv: &[impl AsRef<OsStr>], cwd: Option<&Path>) -> Result<u32> {
    let Some(first) = argv.first() else {
        bail!("nothing to run: the command is empty");
    };
    let first = first.as_ref();
    let name = first
        .to_str()
        .with_context(|| format!("cannot start {first:?}: the program name is not UTF-8"))?;
    let program = tools::find(name).with_context(|| {
        format!("cannot start {name}: it is not installed (not found in PATH); install it or choose another program")
    })?;
    let mut fds = [0; 2];
    // SAFETY: `fds` is a valid two-element array.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error()).context("cannot start a program: pipe2");
    }
    // SAFETY: both descriptors are fresh and owned by nobody else.
    let (rd, wr) = unsafe {
        use std::os::fd::FromRawFd;
        (
            std::fs::File::from_raw_fd(fds[0]),
            std::os::fd::OwnedFd::from_raw_fd(fds[1]),
        )
    };
    let wr_fd = std::os::fd::AsRawFd::as_raw_fd(&wr);
    let sigrtmax = libc::SIGRTMAX();
    let mut c = Command::new(&program);
    c.args(argv.iter().skip(1))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    // SAFETY: runs in the forked child before exec and uses only
    // async-signal-safe calls (fork, write, _exit, setsid, sigaction,
    // sigprocmask) on its own stack.
    unsafe {
        c.pre_exec(move || {
            match libc::fork() {
                -1 => return Err(std::io::Error::last_os_error()),
                0 => {}
                pid => {
                    // The intermediate child: report the program's pid, go.
                    let b = pid.to_ne_bytes();
                    libc::write(wr_fd, b.as_ptr().cast(), b.len());
                    libc::_exit(0);
                }
            }
            libc::setsid();
            let mut dfl: libc::sigaction = std::mem::zeroed();
            dfl.sa_sigaction = libc::SIG_DFL;
            for sig in 1..=sigrtmax {
                if sig != libc::SIGKILL && sig != libc::SIGSTOP {
                    libc::sigaction(sig, &dfl, std::ptr::null_mut());
                }
            }
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            Ok(())
        });
    }
    // `spawn` returns once the program has exec'ed, or with the reason it
    // could not: the standard library's error pipe is inherited by the
    // grandchild and closes on its exec.
    let spawned = c.spawn();
    drop(wr);
    let mut child = spawned.with_context(|| format!("cannot start {}", program.display()))?;
    let _ = child.wait();
    let mut b = [0u8; 4];
    (&rd).read_exact(&mut b).with_context(|| {
        format!(
            "cannot start {}: the launch did not report a process id",
            program.display()
        )
    })?;
    Ok(i32::from_ne_bytes(b) as u32)
}

/// Quote an argument for display only (never executed).
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,@+%".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Field `n` (1-based, as in proc(5)) of `/proc/<pid>/stat`.
    fn stat_field(pid: u32, n: usize) -> Option<i64> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest = &s[s.rfind(')')? + 2..];
        rest.split(' ').nth(n - 3)?.parse().ok()
    }

    #[test]
    fn detached_programs_get_their_own_session_and_need_no_reaping() {
        let pid = spawn_detached(&["sleep", "5"], Some(Path::new("/"))).unwrap();
        // Field 4 is the parent, 6 the session.
        assert_ne!(stat_field(pid, 4), Some(i64::from(std::process::id())));
        assert_eq!(stat_field(pid, 6), Some(i64::from(pid)));
        assert_eq!(
            std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap(),
            Path::new("/")
        );
        // Not our child: nothing to wait for, no zombie left behind.
        // SAFETY: plain waitpid on a pid with WNOHANG.
        let r = unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) };
        assert_eq!(r, -1);
        // SAFETY: signalling the program this test started.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };

        let e = spawn_detached(&["rot-no-such-program"], None).unwrap_err();
        assert!(format!("{e:#}").contains("not installed"), "{e:#}");
        assert!(spawn_detached(&[] as &[&str], None).is_err());
    }
}
