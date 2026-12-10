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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elevation {
    None,

    Sudo { interactive: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug)]
pub struct Finished {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub cancelled: bool,
    pub timed_out: Option<Duration>,
}

impl Finished {
    pub fn success(&self) -> bool {
        self.status.success() && !self.cancelled && self.timed_out.is_none()
    }

    pub fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_str(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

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
        } else if let Some(limit) = self.timed_out {
            format!(
                "{what} did not finish within {} s and was stopped",
                limit.as_secs()
            )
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

pub const DEFAULT_CAPTURE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limit {
    Default,
    After(Duration),
    Never,
}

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
    limit: Limit,
}

impl Cmd {
    pub fn tool(name: &str) -> Result<Self> {
        Ok(Self::path(tools::require(name)?))
    }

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
            limit: Limit::Default,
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

    pub fn stdin_secret(mut self, s: Secret) -> Self {
        self.stdin = Some(s);
        self
    }

    pub fn stdin_bytes(mut self, b: impl Into<Vec<u8>>) -> Self {
        self.stdin_plain = Some(b.into());
        self
    }

    pub fn elevate(mut self, e: Elevation) -> Self {
        self.elevation = e;
        self
    }

    pub fn own_process_group(mut self) -> Self {
        self.own_group = true;
        self
    }

    pub fn timeout(mut self, limit: Duration) -> Self {
        self.limit = Limit::After(limit);
        self
    }

    pub fn unbounded(mut self) -> Self {
        self.limit = Limit::Never;
        self
    }

    pub fn interactive(mut self) -> Self {
        self.inherit_stdio = true;
        self
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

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

    fn build_limited(&self, limited: bool) -> Command {
        let mut c = self.build();
        if limited && !self.own_group {
            c.process_group(0);
        }
        c
    }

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

    pub fn capture(&self, cancel: &CancelToken) -> Result<Finished> {
        let limit = match self.limit {
            Limit::Default => Some(DEFAULT_CAPTURE_TIMEOUT),
            Limit::After(d) => Some(d),
            Limit::Never => None,
        };
        self.run_streaming(cancel, limit, |_, _| {})
    }

    pub fn capture_until(&self, stop: &(dyn Fn() -> bool + Sync)) -> Result<Finished> {
        const POLL: Duration = Duration::from_millis(100);
        let cancel = CancelToken::new();
        let done = CancelToken::new();
        thread::scope(|s| {
            s.spawn(|| {
                while !done.wait_timeout(POLL) {
                    if stop() {
                        cancel.cancel();
                        return;
                    }
                }
            });
            let r = self.clone().unbounded().capture(&cancel);
            done.cancel();
            r
        })
    }

    pub fn stream<F>(&self, cancel: &CancelToken, on_line: F) -> Result<Finished>
    where
        F: FnMut(Stream, &str),
    {
        let limit = match self.limit {
            Limit::After(d) => Some(d),
            Limit::Default | Limit::Never => None,
        };
        self.run_streaming(cancel, limit, on_line)
    }

    fn run_streaming<F>(
        &self,
        cancel: &CancelToken,
        limit: Option<Duration>,
        mut on_line: F,
    ) -> Result<Finished>
    where
        F: FnMut(Stream, &str),
    {
        if cancel.is_cancelled() {
            bail!("cancelled before starting {}", self.display());
        }
        let mut c = self.build_limited(limit.is_some());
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
        let pgid = (self.own_group || limit.is_some()).then(|| child.id() as i32);
        if let Some(p) = pgid {
            cancel.register_group(p);
        }
        let watchdog = limit
            .zip(pgid)
            .map(|(limit, pgid)| Watchdog::start(limit, pgid));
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
        let timed_out = watchdog.and_then(Watchdog::finish).and(limit);
        if let Some(p) = pgid {
            cancel.unregister_group(p);
        }
        Ok(Finished {
            status,
            stdout,
            stderr,
            cancelled: cancel.is_cancelled(),
            timed_out,
        })
    }

    pub fn run_checked(&self, cancel: &CancelToken, what: &str) -> Result<Finished> {
        let f = self.capture(cancel)?;
        if !f.success() {
            bail!(f.describe_failure(what));
        }
        Ok(f)
    }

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

        let lines = Lines {
            out: BufReader::new(out),
            child: Some(child),
            cancel: cancel.clone(),
            pgid,
        };
        fed?;
        Ok(lines)
    }

    pub fn detach(&self) -> Result<u32> {
        let mut fds = [0; 2];

        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(std::io::Error::last_os_error()).context("cannot start a program: pipe2");
        }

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

        unsafe {
            c.pre_exec(move || {
                match libc::fork() {
                    -1 => return Err(std::io::Error::last_os_error()),
                    0 => {}
                    pid => {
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

    pub fn detach_app(&self) -> Result<u32> {
        let Some(runner) = scope_runner() else {
            return self.detach();
        };
        let name: String = self
            .program
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let mut args: Vec<OsString> = vec![
            "--user".into(),
            "--scope".into(),
            "--quiet".into(),
            "--collect".into(),
            "--slice=app.slice".into(),
            format!("--unit=app-{name}-{:08x}.scope", scope_nonce()).into(),
            "--".into(),
            self.program.clone().into_os_string(),
        ];
        args.extend(self.args.iter().cloned());
        let mut wrapped = self.clone();
        wrapped.program = runner;
        wrapped.args = args;
        wrapped.detach()
    }

    pub fn exec(&self) -> anyhow::Error {
        let mut c = self.build();
        unsafe {
            c.pre_exec(|| {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
                Ok(())
            });
        }
        let error = c.exec();
        anyhow::Error::new(error).context(format!("cannot start {}", self.program.display()))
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
                unsafe { std::ptr::write_volatile(b, 0) };
            }
            r.context("writing to child stdin")?;
        }
        Ok(())
    }
}

struct Watchdog {
    done: CancelToken,
    thread: thread::JoinHandle<bool>,
}

impl Watchdog {
    fn start(limit: Duration, pgid: i32) -> Watchdog {
        let done = CancelToken::new();
        let wait = done.clone();
        let thread = thread::spawn(move || {
            if wait.wait_timeout(limit) {
                return false;
            }
            unsafe { libc::kill(-pgid, libc::SIGTERM) };
            if !wait.wait_timeout(TERM_GRACE) {
                unsafe { libc::kill(-pgid, libc::SIGKILL) };
            }
            true
        });
        Watchdog { done, thread }
    }

    fn finish(self) -> Option<()> {
        self.done.cancel();
        self.thread.join().ok().filter(|fired| *fired).map(|_| ())
    }
}

pub struct Lines {
    out: BufReader<ChildStdout>,
    child: Option<Child>,
    cancel: CancelToken,
    pgid: i32,
}

const TERM_GRACE: Duration = Duration::from_secs(2);

impl Lines {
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

    pub fn stdout_fd(&self) -> BorrowedFd<'_> {
        self.out.get_ref().as_fd()
    }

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

        unsafe { libc::kill(-self.pgid, libc::SIGTERM) };
        let deadline = Instant::now() + TERM_GRACE;
        while !matches!(child.try_wait(), Ok(Some(_))) {
            if Instant::now() >= deadline {
                unsafe { libc::kill(-self.pgid, libc::SIGKILL) };
                let _ = child.wait();
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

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

fn scope_runner() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    runtime
        .join("systemd")
        .is_dir()
        .then(|| tools::find("systemd-run"))
        .flatten()
}

fn scope_nonce() -> u32 {
    let mut bytes = [0u8; 4];
    let got = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    if got == bytes.len() as isize {
        u32::from_ne_bytes(bytes)
    } else {
        std::process::id()
    }
}

pub fn adopt_orphans() {
    unsafe {
        libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reaped {
    pub pid: u32,
    pub success: bool,
}

pub fn reap_exited() -> Vec<Reaped> {
    let mut out = Vec::new();
    loop {
        let mut status = 0;

        let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
        let Ok(pid) = u32::try_from(pid) else { break };
        if pid == 0 {
            break;
        }
        out.push(Reaped {
            pid,
            success: libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        });
    }
    out
}

fn finish(tool: &str, done: Result<Finished>) -> Result<String, String> {
    let done = done.map_err(|e| format!("{tool}: {e:#}"))?;
    if done.success() {
        Ok(done.stdout_str())
    } else {
        Err(done.describe_failure(tool))
    }
}

pub fn run_tool(tool: &str, args: &[&str]) -> Result<String, String> {
    let cmd = Cmd::tool(tool).map_err(|e| format!("{tool}: {e:#}"))?;
    finish(
        tool,
        cmd.env("LC_ALL", "C")
            .args(args)
            .capture(&CancelToken::new()),
    )
}

pub fn run_elevated(tool: &str, args: &[&str]) -> Result<String, String> {
    let pkexec = Cmd::tool("pkexec")
        .map_err(|_| format!("{tool} needs administrator rights and pkexec (polkit) is missing"))?;
    let program = Cmd::tool(tool).map_err(|e| format!("{tool}: {e:#}"))?;
    let cmd = pkexec
        .arg("env")
        .arg("LC_ALL=C")
        .arg(program.program())
        .args(args);
    finish(tool, cmd.capture(&CancelToken::new()))
}
