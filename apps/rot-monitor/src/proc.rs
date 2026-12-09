use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use rot_sys::signal::{Pidfd, Signal};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stat<'a> {
    pub comm: &'a str,
    pub state: char,
    pub ppid: u32,

    pub ticks: u64,
    pub threads: u32,
    pub start: u64,
}

pub fn parse_stat(text: &str) -> Option<Stat<'_>> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let comm = &text[open + 1..close];
    let mut it = text[close + 1..].split_whitespace();
    let state = it.next()?;
    let ppid = it.next()?;
    let utime = it.nth(9)?;
    let stime = it.next()?;
    let threads = it.nth(4)?;
    let start = it.nth(1)?;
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

pub fn parse_statm(text: &str) -> Option<u64> {
    text.split_whitespace().nth(1)?.parse().ok()
}

pub fn parse_smaps_rollup(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix("Pss:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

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

pub fn cmdline_text(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    s.trim_end_matches('\0').replace('\0', " ")
}

pub fn cpu_percent(prev_ticks: u64, ticks: u64, dt_secs: f64, clk_tck: f64) -> f32 {
    if dt_secs <= 0.0 || clk_tck <= 0.0 {
        return 0.0;
    }
    (ticks.saturating_sub(prev_ticks) as f64 / clk_tck / dt_secs * 100.0) as f32
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: u32,

    pub start: u64,
    pub ppid: u32,
    pub name: Arc<str>,
    pub user: Arc<str>,
    pub uid: u32,
    pub state: char,
    pub cpu: f32,
    pub mem_kb: u64,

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
    round: u64,
}

pub struct ProcSampler {
    root: PathBuf,
    clk_tck: f64,
    page_kb: u64,
    known: HashMap<u32, Known>,
    users: HashMap<u32, Arc<str>>,
    last: Option<Instant>,
    round: u64,
    buf: Vec<u8>,
    names: rot_sys::fsutil::DirNames,
    path: PathBuf,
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
            round: 0,
            buf: Vec::with_capacity(4096),
            names: rot_sys::fsutil::DirNames::new(),
            path: PathBuf::new(),
        }
    }

    pub fn system() -> ProcSampler {
        let mut s = ProcSampler::new(
            "/proc".into(),
            rot_sys::sysconf::clock_ticks() as f64,
            rot_sys::sysconf::page_size(),
        );
        s.load_users();
        s
    }

    fn load_users(&mut self) {
        if let Ok(t) = rot_sys::fsutil::read_capped(std::path::Path::new("/etc/passwd"), 1 << 20) {
            self.users = parse_passwd(&t);
        }
    }

    pub fn reset(&mut self) {
        self.last = None;
        for k in self.known.values_mut() {
            k.ticks = u64::MAX;
        }
    }

    pub fn sample(&mut self, pss_for: &HashSet<u32>, my_uid: u32, out: &mut Vec<Proc>) {
        let now = Instant::now();
        let dt = self.last.map_or(0.0, |t| (now - t).as_secs_f64());
        self.last = Some(now);
        self.round += 1;
        let round = self.round;
        out.clear();
        if self.names.scan(&self.root).is_err() {
            return;
        }
        let path = &mut self.path;
        path.as_mut_os_string().clear();
        path.push(&self.root);
        let mut passwd_stale = false;
        for fname in self.names.iter() {
            let Some(pid) = std::str::from_utf8(fname)
                .ok()
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            path.push(std::ffi::OsStr::from_bytes(fname));
            path.push("stat");
            let ok = read_into(path, &mut self.buf);
            path.pop();
            let Some(st) = ok.then(|| parse_stat(text(&self.buf))).flatten() else {
                path.pop();
                continue;
            };
            let (state, ppid, ticks, threads, start) =
                (st.state, st.ppid, st.ticks, st.threads, st.start);
            let fresh = !matches!(self.known.get(&pid), Some(k) if k.start == start);
            let comm = if fresh {
                st.comm.to_string()
            } else {
                String::new()
            };
            if fresh {
                path.push("status");
                let status = read_into(path, &mut self.buf).then(|| parse_status(text(&self.buf)));
                path.pop();
                path.push("cmdline");
                let cmd = if read_into(path, &mut self.buf) {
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
                        round,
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
            k.round = round;

            let mut mem_kb = 0;
            let mut pss = false;
            if pss_for.contains(&pid) && (my_uid == 0 || k.uid == my_uid) {
                path.push("smaps_rollup");
                if read_into(path, &mut self.buf)
                    && let Some(v) = parse_smaps_rollup(text(&self.buf))
                {
                    mem_kb = v;
                    pss = true;
                }
                path.pop();
            }
            if !pss {
                path.push("statm");
                if read_into(path, &mut self.buf) {
                    mem_kb = parse_statm(text(&self.buf)).unwrap_or(0) * self.page_kb;
                }
                path.pop();
            }
            path.pop();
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
        self.known.retain(|_, k| k.round == round);
        if passwd_stale {
            self.load_users();
        }
    }
}

pub const COLUMNS: [&str; 8] = [
    "Name", "PID", "User", "State", "CPU %", "Memory", "Threads", "Command",
];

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sig {
    Term,
    Kill,
    Stop,
    Cont,
}

impl Sig {
    fn signal(self) -> Signal {
        match self {
            Sig::Term => Signal::Term,
            Sig::Kill => Signal::Kill,
            Sig::Stop => Signal::Stop,
            Sig::Cont => Signal::Cont,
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

#[derive(Debug, PartialEq, Eq)]
pub struct SignalPlan {
    pub send: Vec<u32>,

    pub sudo: Option<String>,
}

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

pub fn same_process(stat_text: &str, start: u64) -> bool {
    parse_stat(stat_text).is_some_and(|s| s.start == start)
}

pub fn send_signal(pid: u32, start: u64, sig: Sig) -> Result<(), String> {
    if pid == 0 || pid > i32::MAX as u32 {
        return Err(format!("{pid} is not a process id"));
    }
    let fd = Pidfd::open(pid).map_err(|e| e.to_string())?;
    let text =
        rot_sys::fsutil::read_capped(std::path::Path::new(&format!("/proc/{pid}/stat")), 1 << 20)
            .map_err(|e| format!("the process is gone ({e})"))?;
    if !same_process(&text, start) {
        return Err("the process ended and its pid was reused; nothing sent".into());
    }
    fd.send(sig.signal()).map_err(|e| e.to_string())
}

pub const NICE_LEVELS: [(&str, i32); 5] = [
    ("Very low", 19),
    ("Low", 10),
    ("Normal", 0),
    ("High", -5),
    ("Very high", -10),
];

pub fn set_priority(pid: u32, start: u64, nice: i32) -> Result<(), String> {
    let text =
        rot_sys::fsutil::read_capped(std::path::Path::new(&format!("/proc/{pid}/stat")), 1 << 20)
            .map_err(|e| format!("the process is gone ({e})"))?;
    if !same_process(&text, start) {
        return Err("the process ended and its pid was reused; nothing changed".into());
    }
    rot_sys::signal::set_priority(pid, nice).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!(
            "not allowed ({e}); raising priority or changing another user's process needs privileges"
        ),
        _ => e.to_string(),
    })
}
