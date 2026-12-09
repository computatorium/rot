//! Argument-vector process spawning.
//!
//! Every external program runs through [`Cmd`]: resolved by absolute path
//! ([`crate::tools`]), never via a shell, with secrets only on stdin.
//! [`Cmd::display`] is safe to log: arguments never carry secrets by
//! construction, and environment values are not shown.

#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]
#![expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "this module is the implementation of process spawning and waiting"
)]

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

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

    /// Start the command and read its standard output line by line. The
    /// child runs in its own process group registered with `cancel`, so
    /// cancelling ends it and [`Lines::next_line`] then returns `None`.
    /// Standard error goes to `/dev/null`; standard input is the secret or
    /// bytes given, else `/dev/null`.
    pub fn spawn_lines(&self, cancel: &CancelToken) -> Result<Lines> {
        if cancel.is_cancelled() {
            bail!("cancelled before starting {}", self.display());
        }
        let mut c = self.build();
        c.process_group(0)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if self.stdin.is_some() || self.stdin_plain.is_some() {
            c.stdin(Stdio::piped());
        } else {
            c.stdin(Stdio::null());
        }
        let mut child = c
            .spawn()
            .with_context(|| format!("could not start {}", self.program.display()))?;
        let pgid = child.id() as i32;
        cancel.register_group(pgid);
        let fed = self.feed_stdin(&mut child);
        let Some(out) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            cancel.unregister_group(pgid);
            bail!("{} has no output", self.display());
        };
        // On an error `lines` is dropped, which ends the child.
        let lines = Lines {
            out: BufReader::new(out),
            child: Some(child),
            cancel: cancel.clone(),
            pgid,
        };
        fed?;
        Ok(lines)
    }

    /// Start a program that outlives the caller (an application the user
    /// launched): argument vector only, standard streams on `/dev/null`,
    /// in its own session with an empty signal mask and every signal at
    /// its default disposition, with this command's environment and
    /// directory. Returns its pid once it has `exec`ed; a failed `exec` is
    /// an error.
    ///
    /// Double fork: the direct child forks the program and exits at once;
    /// it is reaped here before returning, and the program is re-parented
    /// to the session's subreaper or init. No zombie is left and no reaper
    /// thread exists.
    pub fn detach(&self) -> Result<u32> {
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
        let mut c = self.build();
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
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
        // `spawn` returns once the program has exec'ed, or with the reason
        // it could not: the standard library's error pipe is inherited by
        // the grandchild and closes on its exec.
        let spawned = c.spawn();
        drop(wr);
        let mut child =
            spawned.with_context(|| format!("cannot start {}", self.program.display()))?;
        let _ = child.wait();
        let mut b = [0u8; 4];
        (&rd).read_exact(&mut b).with_context(|| {
            format!(
                "cannot start {}: the launch did not report a process id",
                self.program.display()
            )
        })?;
        Ok(i32::from_ne_bytes(b) as u32)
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

/// The standard output of a running command, read line by line. Dropping
/// it ends the child: SIGTERM to its group, a bounded wait, then SIGKILL,
/// and the child is reaped.
pub struct Lines {
    out: BufReader<ChildStdout>,
    child: Option<Child>,
    cancel: CancelToken,
    pgid: i32,
}

/// How long a dropped [`Lines`] waits for the child to obey SIGTERM.
const TERM_GRACE: Duration = Duration::from_secs(2);

impl Lines {
    /// The next line without its line ending, blocking until one arrives;
    /// `None` once the child closed its output (it exited or was
    /// cancelled).
    pub fn next_line(&mut self) -> Option<String> {
        let mut buf = Vec::new();
        match self.out.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(
                String::from_utf8_lossy(&buf)
                    .trim_end_matches(['\n', '\r'])
                    .to_string(),
            ),
        }
    }

    /// The output pipe, for async callers: duplicate it
    /// (`try_clone_to_owned`) and wrap the duplicate in
    /// `async_io::Async`. Lines read that way bypass [`Lines::next_line`].
    pub fn stdout_fd(&self) -> BorrowedFd<'_> {
        self.out.get_ref().as_fd()
    }

    /// Wait for the child to end and return how; call after
    /// [`Lines::next_line`] returned `None`.
    pub fn finish(mut self) -> Option<ExitStatus> {
        self.child.take()?.wait().ok()
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        self.cancel.unregister_group(self.pgid);
        let Some(mut child) = self.child.take() else {
            return;
        };
        // SAFETY: kill(2) on the process group this value created.
        unsafe { libc::kill(-self.pgid, libc::SIGTERM) };
        let deadline = Instant::now() + TERM_GRACE;
        while !matches!(child.try_wait(), Ok(Some(_))) {
            if Instant::now() >= deadline {
                // SAFETY: as above.
                unsafe { libc::kill(-self.pgid, libc::SIGKILL) };
                let _ = child.wait();
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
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

/// Reap every exited child of this process without blocking and return
/// their pids. A process that owns its children (a compositor or session
/// manager) calls this on SIGCHLD.
pub fn reap_exited() -> Vec<u32> {
    let mut out = Vec::new();
    loop {
        let mut status = 0;
        // SAFETY: waitpid with WNOHANG and a valid, live status pointer.
        let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
        let Ok(pid) = u32::try_from(pid) else { break };
        if pid == 0 {
            break;
        }
        out.push(pid);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Field `n` (1-based, as in proc(5)) of `/proc/<pid>/stat`.
    fn stat_field(pid: u32, n: usize) -> Option<i64> {
        let s =
            crate::fsutil::read_capped(Path::new(&format!("/proc/{pid}/stat")), 1 << 12).ok()?;
        let rest = &s[s.rfind(')')? + 2..];
        rest.split(' ').nth(n - 3)?.parse().ok()
    }

    fn sh(script: &str) -> Cmd {
        Cmd::tool("sh").unwrap().args(["-c", script])
    }

    #[test]
    fn lines_arrive_in_order_and_the_exit_status_follows() {
        let mut l = sh("echo one; echo two; echo three; exit 3")
            .spawn_lines(&CancelToken::new())
            .unwrap();
        let got: Vec<String> = std::iter::from_fn(|| l.next_line()).collect();
        assert_eq!(got, ["one", "two", "three"]);
        assert_eq!(l.finish().and_then(|s| s.code()), Some(3));
    }

    #[test]
    fn dropping_lines_ends_and_reaps_the_child() {
        let mut l = sh("echo up; exec sleep 30")
            .spawn_lines(&CancelToken::new())
            .unwrap();
        assert_eq!(l.next_line().as_deref(), Some("up"));
        let pid = l.child.as_ref().unwrap().id() as i32;
        drop(l);
        // Reaped by the drop: nothing left to wait for.
        // SAFETY: plain waitpid on a pid with WNOHANG.
        let r = unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
        assert_eq!(r, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    #[test]
    fn cancelling_ends_the_stream() {
        let cancel = CancelToken::new();
        let mut l = sh("echo up; exec sleep 30").spawn_lines(&cancel).unwrap();
        assert_eq!(l.next_line().as_deref(), Some("up"));
        cancel.cancel();
        assert_eq!(l.next_line(), None);
        assert!(sh("true").spawn_lines(&cancel).is_err());
    }

    #[test]
    fn detached_programs_get_their_own_session_and_need_no_reaping() {
        let dir = std::env::temp_dir().join(format!("rot-detach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out");
        let pid = sh("echo \"$ROT_DETACH_TEST $(pwd)\" > out; exec sleep 5")
            .env("ROT_DETACH_TEST", "marker")
            .cwd(&dir)
            .detach()
            .unwrap();
        // Field 4 is the parent, 6 the session.
        assert_ne!(stat_field(pid, 4), Some(i64::from(std::process::id())));
        assert_eq!(stat_field(pid, 6), Some(i64::from(pid)));
        // Not our child: nothing to wait for, no zombie left behind.
        // SAFETY: plain waitpid on a pid with WNOHANG.
        let r = unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) };
        assert_eq!(r, -1);
        // The program wrote the file before it reached `sleep`.
        let mut written = String::new();
        for _ in 0..200 {
            written = crate::fsutil::read_capped(&out, 1 << 16).unwrap_or_default();
            if !written.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(written.trim(), format!("marker {}", dir.display()));
        // SAFETY: signalling the program this test started.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        let _ = std::fs::remove_dir_all(&dir);

        assert!(
            Cmd::path("/nonexistent/rot-no-such-program")
                .detach()
                .is_err()
        );
    }
}
