use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub total: u64,
    pub idle: u64,
}

pub fn parse_proc_stat(text: &str, mut each: impl FnMut(&str, CpuTimes)) {
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(name) = it.next() else { continue };
        if !name.starts_with("cpu") {
            break;
        }
        let (mut count, mut total, mut idle) = (0usize, 0u64, 0u64);
        for v in it.filter_map(|x| x.parse::<u64>().ok()) {
            if count < 8 {
                total += v;
            }
            if count == 3 || count == 4 {
                idle += v;
            }
            count += 1;
        }
        if count >= 4 {
            each(name, CpuTimes { total, idle });
        }
    }
}

pub fn cpu_busy(prev: CpuTimes, cur: CpuTimes) -> f32 {
    let dt = cur.total.saturating_sub(prev.total);
    if dt == 0 {
        return 0.0;
    }
    let di = cur.idle.saturating_sub(prev.idle).min(dt);
    (100.0 * (dt - di) as f64 / dt as f64) as f32
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemInfo {
    pub total_kb: u64,
    pub available_kb: u64,
    pub swap_total_kb: u64,
    pub swap_free_kb: u64,
}

impl MemInfo {
    pub fn used_kb(&self) -> u64 {
        self.total_kb.saturating_sub(self.available_kb)
    }
    pub fn swap_used_kb(&self) -> u64 {
        self.swap_total_kb.saturating_sub(self.swap_free_kb)
    }
}

pub fn parse_meminfo(text: &str) -> MemInfo {
    let mut m = MemInfo::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let n = v
            .split_whitespace()
            .next()
            .and_then(|x| x.parse().ok())
            .unwrap_or(0);
        match k {
            "MemTotal" => m.total_kb = n,
            "MemAvailable" => m.available_kb = n,
            "SwapTotal" => m.swap_total_kb = n,
            "SwapFree" => m.swap_free_kb = n,
            _ => {}
        }
    }
    m
}

pub fn parse_loadavg(text: &str) -> [f32; 3] {
    let mut it = text.split_whitespace().map(|x| x.parse().unwrap_or(0.0));
    [
        it.next().unwrap_or(0.0),
        it.next().unwrap_or(0.0),
        it.next().unwrap_or(0.0),
    ]
}

pub fn parse_net_dev(text: &str, mut each: impl FnMut(&str, u64, u64)) {
    for line in text.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name == "lo" {
            continue;
        }
        let mut it = rest.split_whitespace().map(|x| x.parse().unwrap_or(0));
        let rx = it.next();
        let tx = it.nth(7);
        if let (Some(rx), Some(tx)) = (rx, tx) {
            each(name, rx, tx);
        }
    }
}

pub fn parse_diskstats(
    text: &str,
    is_disk: &mut dyn FnMut(&str) -> bool,
    mut each: impl FnMut(&str, u64, u64),
) {
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(name), Some(rd)) = (it.nth(2), it.nth(2)) else {
            continue;
        };
        let Some(wr) = it.nth(3) else {
            continue;
        };
        if !is_disk(name) {
            continue;
        }
        let rd: u64 = rd.parse().unwrap_or(0);
        let wr: u64 = wr.parse().unwrap_or(0);
        each(name, rd * 512, wr * 512);
    }
}

fn put(rows: &mut Vec<(String, f64, f64)>, used: &mut usize, name: &str, a: f64, b: f64) {
    match rows.get_mut(*used) {
        Some(row) => {
            row.0.clear();
            row.0.push_str(name);
            row.1 = a;
            row.2 = b;
        }
        None => rows.push((name.to_string(), a, b)),
    }
    *used += 1;
}

fn swap_prev<V: Copy>(map: &mut HashMap<String, V>, name: &str, now: V) -> Option<V> {
    match map.get_mut(name) {
        Some(slot) => Some(std::mem::replace(slot, now)),
        None => {
            map.insert(name.to_string(), now);
            None
        }
    }
}

pub fn counter_rate(prev: u64, cur: u64, dt: f64) -> f64 {
    if dt <= 0.0 || cur < prev {
        0.0
    } else {
        (cur - prev) as f64 / dt
    }
}

pub fn parse_milli(text: &str) -> Option<f32> {
    text.trim().parse::<i64>().ok().map(|v| v as f32 / 1000.0)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub cpu: f32,
    pub mem: MemInfo,
    pub load: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filesystem {
    pub mount: String,
    pub fstype: String,
    pub used: u64,
    pub total: u64,
}

fn put_filesystem(rows: &mut Vec<Filesystem>, used: &mut usize, mount: &Path, fstype: &str) {
    use std::fmt::Write;
    let slot = match rows.get_mut(*used) {
        Some(row) => row,
        None => {
            rows.push(Filesystem {
                mount: String::new(),
                fstype: String::new(),
                used: 0,
                total: 0,
            });
            let Some(row) = rows.last_mut() else { return };
            row
        }
    };
    slot.mount.clear();
    let _ = write!(slot.mount, "{}", mount.display());
    slot.fstype.clear();
    slot.fstype.push_str(fstype);
    *used += 1;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub busy: Option<f32>,
    pub vram: Option<(u64, u64)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resources {
    pub summary: Summary,
    pub cores: Vec<f32>,
    pub nets: Vec<(String, f64, f64)>,
    pub disks: Vec<(String, f64, f64)>,

    pub gpus: Vec<Gpu>,

    pub temps: Vec<(String, f32)>,

    pub filesystems: Vec<Filesystem>,
}

fn read(path: &Path, buf: &mut String) -> bool {
    use std::io::Read;
    buf.clear();
    fs::File::open(path)
        .and_then(|mut f| f.read_to_string(buf))
        .is_ok()
}

struct ProcPaths {
    stat: PathBuf,
    meminfo: PathBuf,
    loadavg: PathBuf,
    net_dev: PathBuf,
    diskstats: PathBuf,
}

pub struct ResSampler {
    sys_root: PathBuf,
    drm_root: PathBuf,
    hwmon_root: PathBuf,
    paths: ProcPaths,
    cpu_prev: HashMap<String, CpuTimes>,
    net_prev: HashMap<String, (u64, u64)>,
    disk_prev: HashMap<String, (u64, u64)>,
    disk_ok: HashMap<String, bool>,
    last: Option<Instant>,
    buf: String,
    scan: Scan,
}

#[derive(Default)]
struct Scan {
    names: rot_sys::fsutil::DirNames,
    inner: rot_sys::fsutil::DirNames,
    path: PathBuf,
    file: String,
    chip: String,
    driver: Vec<u8>,
    mounts: Vec<u8>,
    target: Vec<u8>,
    seen: String,
}

fn set_path(path: &mut PathBuf, base: &Path, parts: &[&str]) {
    path.as_mut_os_string().clear();
    path.push(base);
    for p in parts {
        path.push(p);
    }
}

fn put_pair(rows: &mut Vec<(String, f32)>, used: &mut usize, name: std::fmt::Arguments, v: f32) {
    use std::fmt::Write;
    let slot = match rows.get_mut(*used) {
        Some(row) => row,
        None => {
            rows.push((String::new(), 0.0));
            let Some(row) = rows.last_mut() else { return };
            row
        }
    };
    slot.0.clear();
    let _ = slot.0.write_fmt(name);
    slot.1 = v;
    *used += 1;
}

impl ResSampler {
    pub fn new(proc_root: PathBuf, sys_root: PathBuf) -> ResSampler {
        ResSampler {
            paths: ProcPaths {
                stat: proc_root.join("stat"),
                meminfo: proc_root.join("meminfo"),
                loadavg: proc_root.join("loadavg"),
                net_dev: proc_root.join("net/dev"),
                diskstats: proc_root.join("diskstats"),
            },
            drm_root: sys_root.join("class/drm"),
            hwmon_root: sys_root.join("class/hwmon"),
            sys_root,
            cpu_prev: HashMap::new(),
            net_prev: HashMap::new(),
            disk_prev: HashMap::new(),
            disk_ok: HashMap::new(),
            last: None,
            buf: String::new(),
            scan: Scan::default(),
        }
    }

    pub fn system() -> ResSampler {
        ResSampler::new("/proc".into(), "/sys".into())
    }

    pub fn reset(&mut self) {
        self.cpu_prev.clear();
        self.net_prev.clear();
        self.disk_prev.clear();
        self.last = None;
    }

    pub fn summary(&mut self) -> Summary {
        let mut s = Summary::default();
        if read(&self.paths.stat, &mut self.buf) {
            let prev = &mut self.cpu_prev;
            parse_proc_stat(&self.buf, |name, t| {
                if name == "cpu" {
                    s.cpu = swap_prev(prev, name, t).map_or(0.0, |p| cpu_busy(p, t));
                }
            });
        }
        if read(&self.paths.meminfo, &mut self.buf) {
            s.mem = parse_meminfo(&self.buf);
        }
        if read(&self.paths.loadavg, &mut self.buf) {
            s.load = parse_loadavg(&self.buf);
        }
        s
    }

    pub fn sample(&mut self, r: &mut Resources) {
        let now = Instant::now();
        let dt = self.last.map_or(0.0, |t| (now - t).as_secs_f64());
        self.last = Some(now);
        r.summary = Summary::default();
        r.cores.clear();
        let (mut nets, mut disks) = (0, 0);
        if read(&self.paths.stat, &mut self.buf) {
            let prev = &mut self.cpu_prev;
            parse_proc_stat(&self.buf, |name, t| {
                let busy = swap_prev(prev, name, t).map_or(0.0, |p| cpu_busy(p, t));
                if name == "cpu" {
                    r.summary.cpu = busy;
                } else {
                    r.cores.push(busy);
                }
            });
        }
        if read(&self.paths.meminfo, &mut self.buf) {
            r.summary.mem = parse_meminfo(&self.buf);
        }
        if read(&self.paths.loadavg, &mut self.buf) {
            r.summary.load = parse_loadavg(&self.buf);
        }
        if read(&self.paths.net_dev, &mut self.buf) {
            let prev = &mut self.net_prev;
            parse_net_dev(&self.buf, |name, rx, tx| {
                let (prx, ptx) = swap_prev(prev, name, (rx, tx)).unwrap_or((rx, tx));
                put(
                    &mut r.nets,
                    &mut nets,
                    name,
                    counter_rate(prx, rx, dt),
                    counter_rate(ptx, tx, dt),
                );
            });
            r.nets.truncate(nets);
            retain_names(&mut self.net_prev, &r.nets);
        }
        if read(&self.paths.diskstats, &mut self.buf) {
            let (sys, ok) = (&self.sys_root, &mut self.disk_ok);
            let mut is_disk = |n: &str| {
                if let Some(known) = ok.get(n) {
                    return *known;
                }
                let found = !n.starts_with("loop")
                    && !n.starts_with("ram")
                    && sys.join("block").join(n).exists();
                ok.insert(n.to_string(), found);
                found
            };
            let prev = &mut self.disk_prev;
            parse_diskstats(&self.buf, &mut is_disk, |name, rd, wr| {
                let (prd, pwr) = swap_prev(prev, name, (rd, wr)).unwrap_or((rd, wr));
                put(
                    &mut r.disks,
                    &mut disks,
                    name,
                    counter_rate(prd, rd, dt),
                    counter_rate(pwr, wr, dt),
                );
            });
            r.disks.truncate(disks);
            retain_names(&mut self.disk_prev, &r.disks);
            retain_names(&mut self.disk_ok, &r.disks);
        }
        self.gpus(&mut r.gpus);
        self.temps(&mut r.temps);
        self.filesystems(&mut r.filesystems);
    }

    fn filesystems(&mut self, out: &mut Vec<Filesystem>) {
        let sc = &mut self.scan;
        sc.seen.clear();
        let seen = &mut sc.seen;
        let mut used = 0;
        rot_sys::fsutil::each_mount(&mut sc.mounts, &mut sc.target, |target, fstype, source| {
            if !source.starts_with("/dev/") || seen.split('\n').any(|s| s == source) {
                return;
            }
            seen.push_str(source);
            seen.push('\n');
            if let Ok((free, total)) = rot_sys::fsutil::try_space(target)
                && total > 0
            {
                put_filesystem(out, &mut used, target, fstype);
                if let Some(row) = out.get_mut(used - 1) {
                    row.used = total.saturating_sub(free);
                    row.total = total;
                }
            }
        });
        out.truncate(used);
    }

    fn gpus(&mut self, out: &mut Vec<Gpu>) {
        out.clear();
        let sc = &mut self.scan;
        let drm = &self.drm_root;
        if sc.names.scan(drm).is_err() {
            return;
        }
        sc.names.sort();
        for name in sc.names.iter() {
            let Some(digits) = name.strip_prefix(b"card") else {
                continue;
            };
            if !digits.iter().all(u8::is_ascii_digit) {
                continue;
            }
            let Ok(card) = std::str::from_utf8(name) else {
                continue;
            };
            let mut number = |file: &str| {
                set_path(&mut sc.path, drm, &[card, "device", file]);
                read(&sc.path, &mut self.buf)
                    .then(|| self.buf.trim().parse::<u64>().ok())
                    .flatten()
            };
            let busy = number("gpu_busy_percent").map(|b| b as f32);
            let vram = number("mem_info_vram_used")
                .zip(number("mem_info_vram_total"))
                .filter(|(_, total)| *total > 0);
            if busy.is_none() && vram.is_none() {
                continue;
            }
            set_path(&mut sc.path, drm, &[card, "device", "driver"]);
            let driver = rot_sys::fsutil::link_name_into(&sc.path, &mut sc.driver)
                .ok()
                .and_then(|()| std::str::from_utf8(&sc.driver).ok())
                .unwrap_or("");
            out.push(Gpu {
                name: format!("{card} {driver}").trim_end().to_string(),
                busy,
                vram,
            });
        }
    }

    fn temps(&mut self, out: &mut Vec<(String, f32)>) {
        let mut used = 0;
        let sc = &mut self.scan;
        let hwmon = &self.hwmon_root;
        if sc.names.scan(hwmon).is_ok() {
            sc.names.sort();
            for mon in sc.names.iter() {
                let Ok(mon) = std::str::from_utf8(mon) else {
                    continue;
                };
                set_path(&mut sc.path, hwmon, &[mon, "name"]);
                if !read(&sc.path, &mut self.buf) {
                    continue;
                }
                sc.chip.clear();
                sc.chip.push_str(self.buf.trim());
                set_path(&mut sc.path, hwmon, &[mon]);
                if sc.inner.scan(&sc.path).is_err() {
                    continue;
                }
                sc.inner.sort();
                for input in sc.inner.iter() {
                    let Some(stem) = input
                        .strip_prefix(b"temp")
                        .and_then(|_| input.strip_suffix(b"_input"))
                        .and_then(|s| std::str::from_utf8(s).ok())
                    else {
                        continue;
                    };
                    sc.file.clear();
                    sc.file.push_str(stem);
                    sc.file.push_str("_input");
                    set_path(&mut sc.path, hwmon, &[mon, &sc.file]);
                    if !read(&sc.path, &mut self.buf) {
                        continue;
                    }
                    let Some(t) = parse_milli(&self.buf) else {
                        continue;
                    };
                    sc.file.truncate(stem.len());
                    sc.file.push_str("_label");
                    set_path(&mut sc.path, hwmon, &[mon, &sc.file]);
                    let label = if read(&sc.path, &mut self.buf) {
                        self.buf.trim()
                    } else {
                        stem
                    };
                    put_pair(out, &mut used, format_args!("{} {label}", sc.chip), t);
                }
            }
        }
        out.truncate(used);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RRow {
    pub key: String,
    pub head: bool,
    pub name: String,
    pub frac: Option<f32>,
    pub value: String,
}

fn head(name: &str) -> RRow {
    RRow {
        key: format!("#{name}"),
        head: true,
        name: name.into(),
        frac: None,
        value: String::new(),
    }
}

fn line(key: String, name: &str, frac: Option<f32>, value: String) -> RRow {
    RRow {
        key,
        head: false,
        name: name.into(),
        frac,
        value,
    }
}

fn retain_names<V>(map: &mut HashMap<String, V>, current: &[(String, f64, f64)]) {
    map.retain(|k, _| current.iter().any(|(n, ..)| n == k));
}

const MIN_PEAK: f64 = 1024.0 * 1024.0;

fn scaled(peaks: &mut HashMap<String, f64>, key: &str, now: f64) -> f32 {
    let p = peaks.entry(key.to_string()).or_insert(MIN_PEAK);
    *p = (*p * 0.97).max(now).max(MIN_PEAK);
    (now / *p) as f32
}

pub fn resource_rows(r: &Resources, peaks: &mut HashMap<String, f64>) -> Vec<RRow> {
    use rot_core::fmt::{kib, rate};

    peaks.retain(|k, _| {
        k.strip_prefix("net:")
            .map(|n| r.nets.iter().any(|(m, ..)| m == n))
            .or_else(|| {
                k.strip_prefix("disk:")
                    .map(|n| r.disks.iter().any(|(m, ..)| m == n))
            })
            .unwrap_or(false)
    });
    let mut v = vec![head("CPU")];
    v.push(line(
        "cpu".into(),
        "Total",
        Some(r.summary.cpu / 100.0),
        format!("{:.0} %", r.summary.cpu),
    ));
    for (i, c) in r.cores.iter().enumerate() {
        v.push(line(
            format!("cpu{i}"),
            &format!("Core {i}"),
            Some(c / 100.0),
            format!("{c:.0} %"),
        ));
    }
    let m = &r.summary.mem;
    v.push(head("Memory"));
    let frac = |used: u64, total: u64| (total > 0).then(|| used as f32 / total as f32);
    v.push(line(
        "ram".into(),
        "RAM",
        frac(m.used_kb(), m.total_kb),
        format!("{} of {}", kib(m.used_kb()), kib(m.total_kb)),
    ));
    if m.swap_total_kb > 0 {
        v.push(line(
            "swap".into(),
            "Swap",
            frac(m.swap_used_kb(), m.swap_total_kb),
            format!("{} of {}", kib(m.swap_used_kb()), kib(m.swap_total_kb)),
        ));
    }
    v.push(line(
        "load".into(),
        "Load average",
        None,
        format!(
            "{:.2}  {:.2}  {:.2}",
            r.summary.load[0], r.summary.load[1], r.summary.load[2]
        ),
    ));
    if !r.nets.is_empty() {
        v.push(head("Network"));
        for (n, rx, tx) in &r.nets {
            let key = format!("net:{n}");
            let f = scaled(peaks, &key, rx + tx);
            v.push(line(
                key,
                n,
                Some(f),
                format!("down {}   up {}", rate(*rx), rate(*tx)),
            ));
        }
    }
    if !r.disks.is_empty() {
        v.push(head("Disks"));
        for (n, rd, wr) in &r.disks {
            let key = format!("disk:{n}");
            let f = scaled(peaks, &key, rd + wr);
            v.push(line(
                key,
                n,
                Some(f),
                format!("read {}   write {}", rate(*rd), rate(*wr)),
            ));
        }
    }
    if !r.filesystems.is_empty() {
        v.push(head("File systems"));
        for f in &r.filesystems {
            v.push(line(
                format!("fs:{}", f.mount),
                &f.mount,
                Some(f.used as f32 / f.total as f32),
                format!(
                    "{} of {} ({})",
                    rot_core::fmt::bytes(f.used),
                    rot_core::fmt::bytes(f.total),
                    f.fstype
                ),
            ));
        }
    }
    if !r.gpus.is_empty() {
        v.push(head("GPU"));
        for g in &r.gpus {
            if let Some(busy) = g.busy {
                v.push(line(
                    format!("gpu:{}", g.name),
                    &g.name,
                    Some(busy / 100.0),
                    format!("{busy:.0} % busy"),
                ));
            }
            if let Some((used, total)) = g.vram {
                v.push(line(
                    format!("vram:{}", g.name),
                    &format!("{} memory", g.name),
                    Some(used as f32 / total as f32),
                    format!(
                        "{} of {}",
                        rot_core::fmt::bytes(used),
                        rot_core::fmt::bytes(total)
                    ),
                ));
            }
        }
    }
    if !r.temps.is_empty() {
        v.push(head("Temperatures"));
        for (n, t) in &r.temps {
            v.push(line(
                format!("temp:{n}"),
                n,
                Some(t / 100.0),
                format!("{t:.1} \u{b0}C"),
            ));
        }
    }
    v
}

pub fn status_text(s: &Summary, processes: Option<usize>) -> String {
    use rot_core::fmt::kib;
    let m = &s.mem;
    let pct = (100 * m.used_kb()).checked_div(m.total_kb).unwrap_or(0);
    let mut t = format!(
        "CPU {:.0} %   Memory {} of {} ({pct} %)   Load {:.2} {:.2} {:.2}",
        s.cpu,
        kib(m.used_kb()),
        kib(m.total_kb),
        s.load[0],
        s.load[1],
        s.load[2]
    );
    if let Some(n) = processes {
        t.push_str(&format!("   {n} processes"));
    }
    t
}
