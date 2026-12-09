//! Processes: /proc parsers, the sampler with CPU % from tick deltas, the
//! parent/child forest, sorting and the signal permission rule.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// Fields of /proc/PID/stat that Monitor uses. `comm` borrows the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stat<'a> {
    pub comm: &'a str,
    pub state: char,
    pub ppid: u32,
    /// utime + stime in clock ticks.
    pub ticks: u64,
    pub threads: u32,
    pub start: u64,
}

/// `pid (comm) S ppid ...`: comm may contain spaces and parentheses, so
/// the fields start after the *last* `)`.
pub fn parse_stat(text: &str) -> Option<Stat<'_>> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let comm = &text[open + 1..close];
    let rest: Vec<&str> = text[close + 1..].split_whitespace().collect();
    let &[
        state,
        ppid,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        utime,
        stime,
        _,
        _,
        _,
        _,
        threads,
        _,
        start,
        ..,
    ] = rest.as_slice()
    else {
        return None;
    };
    Some(Stat {
        comm,
        state: state.chars().next()?,
        ppid: ppid.parse().ok()?,
        ticks: utime.parse::<u64>().ok()? + stime.parse::<u64>().ok()?,
        threads: threads.parse().ok()?,
        start: start.parse().ok()?,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub name: String,
    /// Real uid.
    pub uid: u32,
    pub rss_kb: Option<u64>,
}

pub fn parse_status(text: &str) -> Status {
    let mut s = Status::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k {
            "Name" => s.name = v.to_string(),
            "Uid" => {
                s.uid = v
                    .split_whitespace()
                    .next()
                    .and_then(|x| x.parse().ok())
                    .unwrap_or(0)
            }
            "VmRSS" => s.rss_kb = v.split_whitespace().next().and_then(|x| x.parse().ok()),
            _ => {}
        }
    }
    s
}

/// Resident pages (second field of /proc/PID/statm).
pub fn parse_statm(text: &str) -> Option<u64> {
    text.split_whitespace().nth(1)?.parse().ok()
}

/// The `Pss:` line of /proc/PID/smaps_rollup in kB.
pub fn parse_smaps_rollup(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix("Pss:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// /etc/passwd: uid to user name (first entry wins).
pub fn parse_passwd(text: &str) -> HashMap<u32, Arc<str>> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let mut f = line.split(':');
        if let (Some(name), Some(_), Some(uid)) = (f.next(), f.next(), f.next())
            && let Ok(uid) = uid.parse::<u32>()
        {
            m.entry(uid).or_insert_with(|| Arc::from(name));
        }
    }
    m
}

/// /proc/PID/cmdline (NUL separated) as one line.
pub fn cmdline_text(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    s.trim_end_matches('\0').replace('\0', " ")
}

/// CPU use of one process since the last sample: 100 = one full core.
pub fn cpu_percent(prev_ticks: u64, ticks: u64, dt_secs: f64, clk_tck: f64) -> f32 {
    if dt_secs <= 0.0 || clk_tck <= 0.0 {
        return 0.0;
    }
    (ticks.saturating_sub(prev_ticks) as f64 / clk_tck / dt_secs * 100.0) as f32
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: u32,
    /// Start time in clock ticks since boot: with `pid` it identifies the
    /// process for good, since a pid can be reused.
    pub start: u64,
    pub ppid: u32,
    pub name: Arc<str>,
    pub user: Arc<str>,
    pub uid: u32,
    pub state: char,
    pub cpu: f32,
    pub mem_kb: u64,
    /// `mem_kb` is the proportional set size.
    pub pss: bool,
    pub threads: u32,
    pub cmdline: Arc<str>,
}

struct Known {
    start: u64,
    ticks: u64,
    name: Arc<str>,
    uid: u32,
    user: Arc<str>,
    cmdline: Arc<str>,
}

/// Reads processes from a /proc directory.
pub struct ProcSampler {
    root: PathBuf,
    clk_tck: f64,
    page_kb: u64,
    known: HashMap<u32, Known>,
    users: HashMap<u32, Arc<str>>,
    last: Option<Instant>,
    buf: Vec<u8>,
}

fn read_into(path: &std::path::Path, buf: &mut Vec<u8>) -> bool {
    buf.clear();
    fs::File::open(path)
        .and_then(|mut f| f.read_to_end(buf))
        .is_ok()
}

fn text(buf: &[u8]) -> &str {
    std::str::from_utf8(buf).unwrap_or("")
}

impl ProcSampler {
    pub fn new(root: PathBuf, clk_tck: f64, page_bytes: u64) -> ProcSampler {
        ProcSampler {
            root,
            clk_tck,
            page_kb: (page_bytes / 1024).max(1),
            known: HashMap::new(),
            users: HashMap::new(),
            last: None,
            buf: Vec::with_capacity(4096),
        }
    }

    pub fn system() -> ProcSampler {
        // SAFETY: sysconf has no preconditions.
        let (tck, page) = unsafe {
            (
                libc::sysconf(libc::_SC_CLK_TCK),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        let mut s = ProcSampler::new(
            "/proc".into(),
            if tck > 0 { tck as f64 } else { 100.0 },
            if page > 0 { page as u64 } else { 4096 },
        );
        s.load_users();
        s
    }

    fn load_users(&mut self) {
        if let Ok(t) = fs::read_to_string("/etc/passwd") {
            self.users = parse_passwd(&t);
        }
    }

    /// Forget the tick history: the next sample reports 0 % everywhere.
    pub fn reset(&mut self) {
        self.last = None;
        for k in self.known.values_mut() {
            k.ticks = u64::MAX;
        }
    }

    /// All processes. PSS is read (smaps_rollup) only for `pss_for`.
    pub fn sample(&mut self, pss_for: &HashSet<u32>, my_uid: u32) -> Vec<Proc> {
        let now = Instant::now();
        let dt = self.last.map_or(0.0, |t| (now - t).as_secs_f64());
        self.last = Some(now);
        let mut out = Vec::with_capacity(self.known.len().max(256));
        let Ok(dir) = fs::read_dir(&self.root) else {
            return out;
        };
        let mut seen = HashSet::with_capacity(self.known.len());
        let mut path = self.root.clone();
        let mut passwd_stale = false;
        for e in dir.flatten() {
            let fname = e.file_name();
            let Some(pid) = fname.to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            path.push(&fname);
            path.push("stat");
            let ok = read_into(&path, &mut self.buf);
            path.pop();
            let Some(st) = ok.then(|| parse_stat(text(&self.buf))).flatten() else {
                path.pop();
                continue;
            };
            let (comm, state, ppid, ticks, threads, start) = (
                st.comm.to_string(),
                st.state,
                st.ppid,
                st.ticks,
                st.threads,
                st.start,
            );
            let fresh = !matches!(self.known.get(&pid), Some(k) if k.start == start);
            if fresh {
                // New process (or a reused pid): read the static facts once.
                path.push("status");
                let status = read_into(&path, &mut self.buf).then(|| parse_status(text(&self.buf)));
                path.pop();
                path.push("cmdline");
                let cmd = if read_into(&path, &mut self.buf) {
                    cmdline_text(&self.buf)
                } else {
                    String::new()
                };
                path.pop();
                let st = status.unwrap_or_default();
                let user = match self.users.get(&st.uid) {
                    Some(u) => u.clone(),
                    None => {
                        passwd_stale = true;
                        Arc::from(st.uid.to_string())
                    }
                };
                let name: Arc<str> = if st.name.is_empty() {
                    Arc::from(comm.as_str())
                } else {
                    Arc::from(st.name)
                };
                let cmdline: Arc<str> = if cmd.is_empty() {
                    // Kernel threads have no command line.
                    Arc::from(format!("[{name}]"))
                } else {
                    Arc::from(cmd)
                };
                self.known.insert(
                    pid,
                    Known {
                        start,
                        ticks,
                        name,
                        uid: st.uid,
                        user,
                        cmdline,
                    },
                );
            }
            let Some(k) = self.known.get_mut(&pid) else {
                path.pop();
                continue;
            };
            let cpu = if fresh || k.ticks == u64::MAX {
                0.0
            } else {
                cpu_percent(k.ticks, ticks, dt, self.clk_tck)
            };
            k.ticks = ticks;
            // Memory: PSS where asked for and readable, else resident set.
            let mut mem_kb = 0;
            let mut pss = false;
            if pss_for.contains(&pid) && (my_uid == 0 || k.uid == my_uid) {
                path.push("smaps_rollup");
                if read_into(&path, &mut self.buf)
                    && let Some(v) = parse_smaps_rollup(text(&self.buf))
                {
                    mem_kb = v;
                    pss = true;
                }
                path.pop();
            }
            if !pss {
                path.push("statm");
                if read_into(&path, &mut self.buf) {
                    mem_kb = parse_statm(text(&self.buf)).unwrap_or(0) * self.page_kb;
                }
                path.pop();
            }
            path.pop();
            seen.insert(pid);
            out.push(Proc {
                pid,
                start,
                ppid,
                name: k.name.clone(),
                user: k.user.clone(),
                uid: k.uid,
                state,
                cpu,
                mem_kb,
                pss,
                threads,
                cmdline: k.cmdline.clone(),
            });
        }
        self.known.retain(|p, _| seen.contains(p));
        if passwd_stale {
            self.load_users();
        }
        out
    }
}

// ── sorting and the forest ─────────────────────────────────────────────

pub const COLUMNS: [&str; 8] = [
    "Name", "PID", "User", "State", "CPU %", "Memory", "Threads", "Command",
];

/// Order two processes by a column of [`COLUMNS`]; ties by pid.
pub fn compare(column: usize, a: &Proc, b: &Proc) -> Ordering {
    let o = match column {
        0 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        1 => a.pid.cmp(&b.pid),
        2 => a.user.cmp(&b.user),
        3 => a.state.cmp(&b.state),
        4 => a.cpu.total_cmp(&b.cpu),
        5 => a.mem_kb.cmp(&b.mem_kb),
        6 => a.threads.cmp(&b.threads),
        _ => a.cmdline.cmp(&b.cmdline),
    };
    o.then(a.pid.cmp(&b.pid))
}

/// Processes by parent. `roots` have no parent among the sampled
/// processes. Siblings follow `cmp`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Forest {
    pub roots: Vec<u32>,
    pub children: HashMap<u32, Vec<u32>>,
}

pub fn build_forest(procs: &[Proc], cmp: &dyn Fn(&Proc, &Proc) -> Ordering) -> Forest {
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut f = Forest::default();
    let mut sorted: Vec<&Proc> = procs.iter().collect();
    sorted.sort_by(|a, b| cmp(a, b));
    for p in sorted {
        if p.ppid != p.pid && by_pid.contains_key(&p.ppid) {
            f.children.entry(p.ppid).or_default().push(p.pid);
        } else {
            f.roots.push(p.pid);
        }
    }
    // A cycle (pid reuse between two reads) leaves its members unreachable:
    // promote one member per cycle so no process disappears.
    let mut reach = HashSet::new();
    let mark = |root: u32, reach: &mut HashSet<u32>, f: &Forest| {
        let mut stack = vec![root];
        while let Some(p) = stack.pop() {
            if reach.insert(p)
                && let Some(c) = f.children.get(&p)
            {
                stack.extend(c);
            }
        }
    };
    for r in f.roots.clone() {
        mark(r, &mut reach, &f);
    }
    for p in procs {
        if !reach.contains(&p.pid) {
            if let Some(c) = f.children.get_mut(&p.ppid) {
                c.retain(|x| *x != p.pid);
            }
            f.roots.push(p.pid);
            mark(p.pid, &mut reach, &f);
        }
    }
    f
}

pub fn matches_filter(p: &Proc, needle_lower: &str) -> bool {
    needle_lower.is_empty()
        || p.name.to_lowercase().contains(needle_lower)
        || p.user.to_lowercase().contains(needle_lower)
        || p.cmdline.to_lowercase().contains(needle_lower)
        || p.pid.to_string().contains(needle_lower)
}

// ── signals ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sig {
    Term,
    Kill,
    Stop,
    Cont,
}

impl Sig {
    pub fn number(self) -> i32 {
        match self {
            Sig::Term => libc::SIGTERM,
            Sig::Kill => libc::SIGKILL,
            Sig::Stop => libc::SIGSTOP,
            Sig::Cont => libc::SIGCONT,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Sig::Term => "TERM",
            Sig::Kill => "KILL",
            Sig::Stop => "STOP",
            Sig::Cont => "CONT",
        }
    }
}

/// What to do with a set of target processes.
#[derive(Debug, PartialEq, Eq)]
pub struct SignalPlan {
    /// Signal these ourselves (same user, or we are root).
    pub send: Vec<u32>,
    /// For the rest: the exact command to run with privileges.
    pub sudo: Option<String>,
}

/// The permission rule: only processes of the current user are signalled
/// without privilege (root may signal anything); for the others Monitor
/// shows `sudo kill -SIG pid...` and never asks for a password itself.
/// `targets` are `(pid, uid)`.
pub fn plan_signal(targets: &[(u32, u32)], my_uid: u32, sig: Sig) -> SignalPlan {
    let mut send = Vec::new();
    let mut other = Vec::new();
    for (pid, uid) in targets {
        if *pid == 0 || *pid > i32::MAX as u32 {
            continue;
        }
        if my_uid == 0 || *uid == my_uid {
            send.push(*pid);
        } else {
            other.push(pid.to_string());
        }
    }
    let sudo =
        (!other.is_empty()).then(|| format!("sudo kill -{} {}", sig.name(), other.join(" ")));
    SignalPlan { send, sudo }
}

/// Does this /proc/PID/stat text belong to the process that started at
/// `start` ticks? A recycled pid has a different start time.
pub fn same_process(stat_text: &str, start: u64) -> bool {
    parse_stat(stat_text).is_some_and(|s| s.start == start)
}

/// Signal the process `(pid, start)`. A pidfd is opened first and the start
/// time is read afterwards, so the check and the delivery name the same
/// process even when the pid is recycled meanwhile; the signal goes through
/// the pidfd, never through the number. Refuses pid 0 and pids that would be
/// read as a process group by the kernel.
pub fn send_signal(pid: u32, start: u64, sig: Sig) -> Result<(), String> {
    use std::os::fd::{FromRawFd, OwnedFd};
    if pid == 0 || pid > i32::MAX as u32 {
        return Err(format!("{pid} is not a process id"));
    }
    // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: `fd` is a fresh descriptor that nothing else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map_err(|e| format!("the process is gone ({e})"))?;
    if !same_process(&text, start) {
        return Err("the process ended and its pid was reused; nothing sent".into());
    }
    // SAFETY: pidfd_send_signal on an owned pidfd with a valid signal and no
    // siginfo.
    let r = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            std::os::fd::AsRawFd::as_raw_fd(&fd),
            sig.number(),
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

/// The caller's real uid.
pub fn my_uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "1234 (tmux: server (x)) S 1 1234 1234 0 -1 4194560 1000 0 5 0 \
150 50 0 0 20 0 3 0 987654 12345678 900 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 2 0 0 0 0 0\n";

    #[test]
    fn stat_with_parentheses_in_comm() {
        let s = parse_stat(STAT).unwrap();
        assert_eq!(s.comm, "tmux: server (x)");
        assert_eq!(s.state, 'S');
        assert_eq!(s.ppid, 1);
        assert_eq!(s.ticks, 200);
        assert_eq!(s.threads, 3);
        assert_eq!(s.start, 987_654);
        assert!(parse_stat("garbage").is_none());
        assert!(parse_stat("1 (a) S 1 2").is_none());
    }

    #[test]
    fn status_statm_smaps_cmdline_passwd() {
        let s = parse_status(
            "Name:\tfirefox\nUmask:\t0022\nState:\tS (sleeping)\nUid:\t1000\t1000\t1000\t1000\n\
VmRSS:\t  204800 kB\n",
        );
        assert_eq!(
            s,
            Status {
                name: "firefox".into(),
                uid: 1000,
                rss_kb: Some(204_800)
            }
        );
        assert_eq!(parse_statm("5000 1200 300 10 0 900 0\n"), Some(1200));
        let smaps = "55d0-7ffc ---p 00000000 00:00 0 [rollup]\nRss:  4000 kB\nPss:  1234 kB\nPss_Anon: 5 kB\n";
        assert_eq!(parse_smaps_rollup(smaps), Some(1234));
        assert_eq!(parse_smaps_rollup("Rss: 1 kB\n"), None);
        assert_eq!(
            cmdline_text(b"/usr/bin/foo\0--bar\0baz\0"),
            "/usr/bin/foo --bar baz"
        );
        let pw =
            parse_passwd("root:x:0:0::/root:/bin/sh\nmal:x:1000:1000::/home/mal:/bin/zsh\nbad\n");
        assert_eq!(&*pw[&1000], "mal");
        assert_eq!(pw.len(), 2);
    }

    #[test]
    fn cpu_percent_from_tick_deltas() {
        // 100 ticks/s: 50 ticks in 1 s is half a core, 200 in 1 s two cores.
        assert!((cpu_percent(1000, 1050, 1.0, 100.0) - 50.0).abs() < 1e-4);
        assert!((cpu_percent(0, 200, 1.0, 100.0) - 200.0).abs() < 1e-4);
        assert!((cpu_percent(0, 50, 2.0, 100.0) - 25.0).abs() < 1e-4);
        assert_eq!(cpu_percent(10, 20, 0.0, 100.0), 0.0);
        // Ticks that went backwards (pid reuse) are not negative.
        assert_eq!(cpu_percent(500, 100, 1.0, 100.0), 0.0);
    }

    #[test]
    fn recycled_pid_is_not_the_same_process() {
        let text = "42 (x y) S 1 1 1 0 -1 0 0 0 0 0 5 6 0 0 20 0 3 0 777 0 0";
        assert!(same_process(text, 777));
        assert!(!same_process(text, 778));
        assert!(!same_process("garbage", 777));
    }

    #[test]
    fn send_signal_refuses_a_reused_pid() {
        // Our own pid with a start time that cannot be ours: nothing is sent.
        let e = send_signal(std::process::id(), u64::MAX, Sig::Cont).unwrap_err();
        assert!(e.contains("reused"), "{e}");
    }

    fn p(pid: u32, ppid: u32, name: &str, cpu: f32) -> Proc {
        Proc {
            pid,
            start: 1,
            ppid,
            name: name.into(),
            user: "u".into(),
            uid: 1000,
            state: 'S',
            cpu,
            mem_kb: 0,
            pss: false,
            threads: 1,
            cmdline: name.into(),
        }
    }

    #[test]
    fn forest_orders_siblings_and_promotes_orphans_and_cycles() {
        let procs = vec![
            p(1, 0, "init", 0.0),
            p(10, 1, "b", 5.0),
            p(11, 1, "a", 9.0),
            p(12, 10, "c", 1.0),
            p(50, 999, "orphan", 0.0),
            // A cycle: neither is reachable from a root.
            p(60, 61, "x", 0.0),
            p(61, 60, "y", 0.0),
            p(70, 70, "self", 0.0),
        ];
        let by_cpu = |a: &Proc, b: &Proc| compare(4, b, a);
        let f = build_forest(&procs, &by_cpu);
        assert_eq!(f.children[&1], vec![11, 10]);
        assert_eq!(f.children[&10], vec![12]);
        assert!(f.roots.contains(&1) && f.roots.contains(&50) && f.roots.contains(&70));
        // Every process is in the forest exactly once.
        let mut all: Vec<u32> = f.roots.clone();
        let mut stack = f.roots.clone();
        let mut n = f.roots.len();
        while let Some(x) = stack.pop() {
            if let Some(c) = f.children.get(&x) {
                n += c.len();
                all.extend(c);
                stack.extend(c);
            }
        }
        assert_eq!(n, procs.len(), "{all:?}");
        let by_name = |a: &Proc, b: &Proc| compare(0, a, b);
        assert_eq!(build_forest(&procs, &by_name).children[&1], vec![11, 10]);
    }

    #[test]
    fn filter_matches_name_user_command_and_pid() {
        let mut x = p(4242, 1, "Firefox", 0.0);
        x.cmdline = "/usr/lib/firefox/firefox --new-window".into();
        assert!(matches_filter(&x, ""));
        assert!(matches_filter(&x, "fire"));
        assert!(matches_filter(&x, "new-window"));
        assert!(matches_filter(&x, "424"));
        assert!(!matches_filter(&x, "chrome"));
    }

    #[test]
    fn only_own_processes_are_signalled_others_get_a_sudo_command() {
        let targets = [(100, 1000), (200, 0), (300, 1000), (400, 33)];
        let plan = plan_signal(&targets, 1000, Sig::Term);
        assert_eq!(plan.send, vec![100, 300]);
        assert_eq!(plan.sudo.as_deref(), Some("sudo kill -TERM 200 400"));
        let plan = plan_signal(&targets[..1], 1000, Sig::Kill);
        assert_eq!(plan.sudo, None);
        // Root needs no sudo.
        let plan = plan_signal(&targets, 0, Sig::Stop);
        assert_eq!(plan.send.len(), 4);
        assert_eq!(plan.sudo, None);
        // Pids the kernel would read as groups are never targets.
        assert!(plan_signal(&[(0, 1000)], 1000, Sig::Kill).send.is_empty());
        assert!(send_signal(0, 0, Sig::Kill).is_err());
        assert!(send_signal(u32::MAX, 0, Sig::Kill).is_err());
    }
}
