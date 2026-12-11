#![expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "this module is the implementation of process spawning and waiting"
)]

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, waitid};
use zeroize::{Zeroize, Zeroizing};

use crate::cancel::{CancelToken, signal_group};
use crate::poll;
use crate::secret::{Grow, Secret};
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
    pub stdout: Zeroizing<Vec<u8>>,
    pub stderr: Zeroizing<Vec<u8>>,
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

pub const DEFAULT_MAX_OUTPUT: usize = 64 << 20;

const READ_CHUNK: usize = 16 << 10;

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
    stdin_plain: Option<Zeroizing<Vec<u8>>>,
    max_output: usize,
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
            max_output: DEFAULT_MAX_OUTPUT,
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
        self.stdin_plain = Some(Zeroizing::new(b.into()));
        self
    }

    pub fn max_output(mut self, bytes: usize) -> Self {
        self.max_output = bytes;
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

    fn elevated(&self) -> bool {
        matches!(self.elevation, Elevation::Sudo { .. }) && !tools::is_root()
    }

    pub fn display(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.elevated() {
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
        let args = &self.args;
        let mut c = if self.elevated() {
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
            c.args(args);
            c
        } else {
            let mut c = Command::new(&self.program);
            c.args(args);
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
        let spawned = spawn_tracked(&mut c);
        let mut child =
            spawned.with_context(|| format!("could not start {}", self.program.display()))?;
        let pgid = self.own_group.then(|| child.id() as i32);
        if let Some(p) = pgid {
            cancel.register_group(p);
        }
        if let Err(e) = self.feed_stdin(&mut child) {
            reap(&mut child, pgid, cancel);
            return Err(e);
        }
        Ok(settle(&mut child, pgid, cancel)?)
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
        let spawned = spawn_tracked(&mut c);
        let mut child =
            spawned.with_context(|| format!("could not start {}", self.program.display()))?;
        let pgid = (self.own_group || limit.is_some()).then(|| child.id() as i32);
        if let Some(p) = pgid {
            cancel.register_group(p);
        }
        let watchdog = limit
            .zip(pgid)
            .map(|(limit, pgid)| Watchdog::start(limit, pgid));
        let (tx, rx) = mpsc::channel::<(Stream, Zeroizing<Vec<u8>>)>();
        let cap = self.max_output as u64;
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
                let mut reader = r.take(cap.saturating_add(1));
                let mut chunk = Zeroizing::new(vec![0u8; READ_CHUNK]);
                loop {
                    match reader.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            let got = Zeroizing::new(chunk.get(..n).unwrap_or_default().to_vec());
                            if tx.send((kind, got)).is_err() {
                                break;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            })
        })
        .collect();
        drop(tx);

        let fed = self.feed_stdin(&mut child);
        if fed.is_err() {
            kill_group(&mut child, pgid);
        }

        let mut stdout = Zeroizing::new(Vec::new());
        let mut stderr = Zeroizing::new(Vec::new());
        let mut line_out = Zeroizing::new(Vec::new());
        let mut line_err = Zeroizing::new(Vec::new());
        let mut exceeded = false;

        for (kind, chunk) in rx {
            let (all, line) = match kind {
                Stream::Stdout => (&mut stdout, &mut line_out),
                Stream::Stderr => (&mut stderr, &mut line_err),
            };
            if all.len() + chunk.len() > self.max_output {
                exceeded = true;
                kill_group(&mut child, pgid);
                break;
            }
            all.reserve_wiped(chunk.len());
            all.extend_from_slice(&chunk);
            for part in chunk.split_inclusive(|b| *b == b'\n') {
                line.reserve_wiped(part.len());
                line.extend_from_slice(part);
                if part.ends_with(b"\n") {
                    emit(&mut on_line, kind, line);
                }
            }
        }
        for (kind, line) in [
            (Stream::Stdout, &mut line_out),
            (Stream::Stderr, &mut line_err),
        ] {
            if !exceeded && !line.is_empty() {
                emit(&mut on_line, kind, line);
            }
        }
        for r in readers {
            let _ = r.join();
        }
        exited_unreaped(&child);
        let timed_out = watchdog.and_then(Watchdog::finish).and(limit);
        let status = settle(&mut child, pgid, cancel)?;
        if exceeded {
            bail!(
                "{} produced more than {} bytes of output and was stopped",
                self.display(),
                self.max_output
            );
        }
        fed?;
        Ok(Finished {
            status,
            stdout,
            stderr,
            cancelled: cancel.is_cancelled(),
            timed_out,
        })
    }

    pub fn capture_detaching(&self, cancel: &CancelToken) -> Result<Finished> {
        if cancel.is_cancelled() {
            bail!("cancelled before starting {}", self.display());
        }
        let limit = match self.limit {
            Limit::Default => Some(DEFAULT_CAPTURE_TIMEOUT),
            Limit::After(d) => Some(d),
            Limit::Never => None,
        };
        let memory = |name: &str| -> Result<File> {
            rustix::fs::memfd_create(name, rustix::fs::MemfdFlags::CLOEXEC)
                .map(File::from)
                .with_context(|| format!("cannot start {}: memfd_create", self.display()))
        };
        let (out, err) = (memory("rot-stdout")?, memory("rot-stderr")?);
        let mut c = self.build_limited(limit.is_some());
        c.stdout(Stdio::from(out.try_clone()?))
            .stderr(Stdio::from(err.try_clone()?));
        if self.stdin.is_some() || self.stdin_plain.is_some() {
            c.stdin(Stdio::piped());
        } else {
            c.stdin(Stdio::null());
        }
        let spawned = spawn_tracked(&mut c);
        let mut child =
            spawned.with_context(|| format!("could not start {}", self.program.display()))?;
        let pgid = (self.own_group || limit.is_some()).then(|| child.id() as i32);
        if let Some(p) = pgid {
            cancel.register_group(p);
        }
        let watchdog = limit
            .zip(pgid)
            .map(|(limit, pgid)| Watchdog::start(limit, pgid));
        let fed = self.feed_stdin(&mut child);
        if fed.is_err() {
            kill_group(&mut child, pgid);
        }
        exited_unreaped(&child);
        let timed_out = watchdog.and_then(Watchdog::finish).and(limit);
        let status = settle(&mut child, pgid, cancel)?;
        fed?;
        let read = |mut f: File| -> Result<Zeroizing<Vec<u8>>> {
            let mut buf = Zeroizing::new(Vec::new());
            f.seek(SeekFrom::Start(0))?;
            f.take(self.max_output as u64).read_to_end(&mut buf)?;
            Ok(buf)
        };
        Ok(Finished {
            status,
            stdout: read(out)?,
            stderr: read(err)?,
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

    pub fn spawn_feed(&self) -> Result<Feed> {
        let mut c = self.build();
        c.process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = spawn_tracked(&mut c)
            .with_context(|| format!("could not start {}", self.program.display()))?;
        let pgid = child.id() as i32;
        let stdin = child.stdin.take();
        let stderr = child.stderr.take().map(|e| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let mut limited = e.take(FEED_STDERR_MAX);
                let _ = limited.read_to_end(&mut buf);
                let _ = std::io::copy(&mut limited.into_inner(), &mut std::io::sink());
                buf
            })
        });
        let feed = Feed {
            stdin,
            child: Some(child),
            stderr,
            pgid,
        };
        if let Some(s) = &feed.stdin {
            poll::set_nonblocking(s.as_fd()).context("making the program's input non-blocking")?;
        }
        Ok(feed)
    }

    pub fn spawn_lines(&self, cancel: &CancelToken) -> Result<Lines> {
        self.spawn_piped(cancel, false).map(|(lines, _)| lines)
    }

    pub fn spawn_conversation(&self, cancel: &CancelToken) -> Result<(Lines, Reply)> {
        let (lines, stdin) = self.spawn_piped(cancel, true)?;
        let stdin = stdin.context("the program has no input")?;
        Ok((lines, Reply(stdin)))
    }

    fn spawn_piped(
        &self,
        cancel: &CancelToken,
        keep_stdin: bool,
    ) -> Result<(Lines, Option<ChildStdin>)> {
        if cancel.is_cancelled() {
            bail!("cancelled before starting {}", self.display());
        }
        let mut c = self.build();
        c.process_group(0)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if keep_stdin || self.stdin.is_some() || self.stdin_plain.is_some() {
            c.stdin(Stdio::piped());
        } else {
            c.stdin(Stdio::null());
        }
        let spawned = spawn_tracked(&mut c);
        let mut child =
            spawned.with_context(|| format!("could not start {}", self.program.display()))?;
        let pgid = child.id() as i32;
        cancel.register_group(pgid);
        let fed = if keep_stdin {
            Ok(())
        } else {
            self.feed_stdin(&mut child)
        };
        let input = child.stdin.take_if(|_| keep_stdin);
        let Some(out) = child.stdout.take() else {
            reap(&mut child, Some(pgid), cancel);
            bail!("{} has no output", self.display());
        };

        let lines = Lines {
            out: BufReader::new(out),
            child: Some(child),
            cancel: cancel.clone(),
            pgid,
            max_line: self.max_output as u64,
        };
        fed?;
        Ok((lines, input))
    }

    pub fn detach(&self) -> Result<u32> {
        let (rd, wr) = poll::pipe().context("cannot start a program: pipe2")?;
        let rd = File::from(rd);
        let wr_fd = wr.as_raw_fd();
        let sigrtmax = libc::SIGRTMAX();
        let mut c = self.build();
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[allow(
            unsafe_code,
            reason = "pre_exec runs between fork and exec; the closure calls only async-signal-safe functions"
        )]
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

        let spawned = spawn_tracked(&mut c);
        drop(wr);
        let mut child =
            spawned.with_context(|| format!("cannot start {}", self.program.display()))?;
        let _ = finish_child(&mut child);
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
        #[allow(
            unsafe_code,
            reason = "pre_exec runs between fork and exec; the closure calls only async-signal-safe functions"
        )]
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

    fn feed_stdin(&self, child: &mut Child) -> Result<()> {
        let data: Option<&[u8]> = match (&self.stdin, &self.stdin_plain) {
            (Some(s), _) => Some(s.expose().as_bytes()),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        if let (Some(data), Some(mut stdin)) = (data, child.stdin.take()) {
            stdin.write_all(data).context("writing to child stdin")?;
        }
        Ok(())
    }
}

fn kill_group(child: &mut Child, pgid: Option<i32>) {
    match pgid {
        Some(p) => signal_group(p, Signal::KILL),
        None => {
            let _ = child.kill();
        }
    }
}

static UNSETTLED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn unsettled() -> MutexGuard<'static, Vec<u32>> {
    UNSETTLED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn spawn_tracked(c: &mut Command) -> std::io::Result<Child> {
    let mut held = unsettled();
    let child = c.spawn()?;
    held.push(child.id());
    Ok(child)
}

fn pid_of(child: &Child) -> Option<Pid> {
    i32::try_from(child.id()).ok().and_then(Pid::from_raw)
}

fn exited_unreaped(child: &Child) {
    let Some(pid) = pid_of(child) else {
        return;
    };
    while let Err(Errno::INTR) = waitid(
        WaitId::Pid(pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
    ) {}
}

pub fn has_exited(child: &Child) -> bool {
    pid_of(child).is_none_or(|pid| {
        !matches!(
            waitid(
                WaitId::Pid(pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
            ),
            Ok(None)
        )
    })
}

pub fn signal_child_group(child: &Child, signal: crate::signal::Signal) {
    if let Ok(pgid) = i32::try_from(child.id()) {
        signal_group(pgid, signal.sig());
    }
}

pub fn finish_child(child: &mut Child) -> std::io::Result<ExitStatus> {
    exited_unreaped(child);
    let status = child.wait();
    let pid = child.id();
    let mut held = unsettled();
    if let Some(i) = held.iter().position(|p| *p == pid) {
        held.swap_remove(i);
    }
    status
}

fn settle(
    child: &mut Child,
    pgid: Option<i32>,
    cancel: &CancelToken,
) -> std::io::Result<ExitStatus> {
    if let Some(p) = pgid {
        exited_unreaped(child);
        cancel.unregister_group(p);
    }
    finish_child(child)
}

fn reap(child: &mut Child, pgid: Option<i32>, cancel: &CancelToken) {
    kill_group(child, pgid);
    let _ = settle(child, pgid, cancel);
}

fn emit<F: FnMut(Stream, &str)>(on_line: &mut F, kind: Stream, line: &mut Zeroizing<Vec<u8>>) {
    let text = Zeroizing::new(String::from_utf8_lossy(line).into_owned());
    on_line(kind, text.trim_end_matches(['\n', '\r']));
    line.zeroize();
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
            signal_group(pgid, Signal::TERM);
            if !wait.wait_timeout(TERM_GRACE) {
                signal_group(pgid, Signal::KILL);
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

pub struct Feed {
    stdin: Option<ChildStdin>,
    child: Option<Child>,
    stderr: Option<thread::JoinHandle<Vec<u8>>>,
    pgid: i32,
}

const FEED_STDERR_MAX: u64 = 64 << 10;

impl Feed {
    pub fn write(&mut self, mut data: &[u8], deadline: Instant) -> std::io::Result<()> {
        use std::io::ErrorKind;
        let Some(s) = self.stdin.as_mut() else {
            return Err(ErrorKind::BrokenPipe.into());
        };
        while !data.is_empty() {
            match s.write(data) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => data = data.get(n..).unwrap_or_default(),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(ErrorKind::TimedOut.into());
                    }
                    let mut e = [poll::Entry::new(s.as_fd(), poll::Interest::Writable)];
                    poll::wait(&mut e, Some(left))?;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub fn running(&mut self) -> bool {
        self.child.as_ref().is_some_and(|c| !has_exited(c))
    }

    pub fn finish(mut self, grace: Duration) -> Result<Finished> {
        drop(self.stdin.take());
        let mut child = self
            .child
            .take()
            .context("the program was already reaped")?;
        let start = Instant::now();
        let mut interrupt = Some(start + grace);
        let deadline = start + grace * 2;
        let mut timed_out = None;
        while !has_exited(&child) {
            if interrupt.is_some_and(|at| Instant::now() >= at) {
                signal_group(self.pgid, Signal::INT);
                interrupt = None;
            }
            if Instant::now() >= deadline {
                signal_group(self.pgid, Signal::KILL);
                timed_out = Some(grace * 2);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let status = finish_child(&mut child)?;
        let stderr = self
            .stderr
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        Ok(Finished {
            status,
            stdout: Zeroizing::new(Vec::new()),
            stderr: Zeroizing::new(stderr),
            cancelled: false,
            timed_out,
        })
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if let Some(mut child) = self.child.take() {
            if !has_exited(&child) {
                signal_group(self.pgid, Signal::KILL);
            }
            let _ = finish_child(&mut child);
        }
    }
}

pub struct Reply(ChildStdin);

impl Reply {
    pub fn send(&mut self, line: &Secret) -> Result<()> {
        let mut buf = Zeroizing::new(Vec::with_capacity(line.expose().len() + 1));
        buf.extend_from_slice(line.expose().as_bytes());
        buf.push(b'\n');
        self.0.write_all(&buf).context("writing to the program")?;
        self.0.flush().context("writing to the program")
    }
}

pub struct Lines {
    out: BufReader<ChildStdout>,
    child: Option<Child>,
    cancel: CancelToken,
    pgid: i32,
    max_line: u64,
}

const TERM_GRACE: Duration = Duration::from_secs(2);

impl Lines {
    pub fn next_line(&mut self) -> Option<String> {
        let mut buf = Zeroizing::new(Vec::new());
        match (&mut self.out)
            .take(self.max_line)
            .read_until(b'\n', &mut buf)
        {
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
        let mut child = self.child.take()?;
        settle(&mut child, Some(self.pgid), &self.cancel).ok()
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        self.cancel.unregister_group(self.pgid);
        let Some(mut child) = self.child.take() else {
            return;
        };

        signal_group(self.pgid, Signal::TERM);
        let deadline = Instant::now() + TERM_GRACE;
        while !has_exited(&child) {
            if Instant::now() >= deadline {
                signal_group(self.pgid, Signal::KILL);
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let _ = finish_child(&mut child);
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
    match rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty()) {
        Ok(4) => u32::from_ne_bytes(bytes),
        _ => std::process::id(),
    }
}

pub fn adopt_orphans() {
    let _ = rustix::process::set_child_subreaper(Some(rustix::process::getpid()));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reaped {
    pub pid: u32,
    pub success: bool,
}

fn direct_children() -> Vec<u32> {
    let mut tasks = crate::fsutil::DirNames::new();
    if tasks.scan(Path::new("/proc/self/task")).is_err() {
        return Vec::new();
    }
    tasks
        .iter()
        .filter_map(|tid| {
            let tid = std::str::from_utf8(tid).ok()?;
            crate::fsutil::read_capped(
                &Path::new("/proc/self/task").join(tid).join("children"),
                1 << 20,
            )
            .ok()
        })
        .flat_map(|list| {
            list.split_whitespace()
                .filter_map(|p| p.parse().ok())
                .collect::<Vec<u32>>()
        })
        .collect()
}

pub fn reap_exited() -> Vec<Reaped> {
    let held = unsettled();
    direct_children()
        .into_iter()
        .filter(|pid| !held.contains(pid))
        .filter_map(|pid| {
            let raw = i32::try_from(pid).ok().and_then(Pid::from_raw)?;
            let status = waitid(
                WaitId::Pid(raw),
                WaitIdOptions::EXITED | WaitIdOptions::NOHANG,
            )
            .ok()??;
            Some(Reaped {
                pid,
                success: status.exit_status() == Some(0),
            })
        })
        .collect()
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
