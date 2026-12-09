//! System resources: CPU, memory, network, disks, GPU, temperatures.
//! Parsers are pure functions over file text; [`ResSampler`] reads the
//! files and keeps the previous counters for rates.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub total: u64,
    pub idle: u64,
}

/// `cpu` and `cpuN` lines of /proc/stat: (name, times). Idle includes
/// iowait.
pub fn parse_proc_stat(text: &str) -> Vec<(String, CpuTimes)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(name) = it.next() else { continue };
        if !name.starts_with("cpu") {
            break;
        }
        let v: Vec<u64> = it.filter_map(|x| x.parse().ok()).collect();
        if v.len() < 4 {
            continue;
        }
        // user nice system idle iowait irq softirq steal (guest is already
        // inside user/nice).
        let total: u64 = v.iter().take(8).sum();
        let idle = v.get(3).copied().unwrap_or(0) + v.get(4).copied().unwrap_or(0);
        out.push((name.to_string(), CpuTimes { total, idle }));
    }
    out
}

/// Busy percentage between two readings.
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

/// /proc/net/dev: (interface, rx bytes, tx bytes), loopback skipped.
pub fn parse_net_dev(text: &str) -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    for line in text.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name == "lo" {
            continue;
        }
        let v: Vec<u64> = rest
            .split_whitespace()
            .map(|x| x.parse().unwrap_or(0))
            .collect();
        if let (Some(&rx), Some(&tx)) = (v.first(), v.get(8)) {
            out.push((name.to_string(), rx, tx));
        }
    }
    out
}

/// /proc/diskstats: (device, bytes read, bytes written) for the devices
/// `is_disk` accepts. Sectors are 512 bytes whatever the device says.
pub fn parse_diskstats(
    text: &str,
    is_disk: &mut dyn FnMut(&str) -> bool,
) -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let &[_, _, name, _, _, rd, _, _, _, wr, ..] = f.as_slice() else {
            continue;
        };
        if !is_disk(name) {
            continue;
        }
        let rd: u64 = rd.parse().unwrap_or(0);
        let wr: u64 = wr.parse().unwrap_or(0);
        out.push((name.to_string(), rd * 512, wr * 512));
    }
    out
}

/// Bytes per second between two counter readings (a counter that went
/// backwards, wrapped or was reset, gives 0).
pub fn counter_rate(prev: u64, cur: u64, dt: f64) -> f64 {
    if dt <= 0.0 || cur < prev {
        0.0
    } else {
        (cur - prev) as f64 / dt
    }
}

/// hwmon `tempN_input` (millidegrees) to degrees Celsius.
pub fn parse_milli(text: &str) -> Option<f32> {
    text.trim().parse::<i64>().ok().map(|v| v as f32 / 1000.0)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub cpu: f32,
    pub mem: MemInfo,
    pub load: [f32; 3],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resources {
    pub summary: Summary,
    pub cores: Vec<f32>,
    pub nets: Vec<(String, f64, f64)>,
    pub disks: Vec<(String, f64, f64)>,
    /// (label, busy percent)
    pub gpus: Vec<(String, f32)>,
    /// (label, degrees Celsius)
    pub temps: Vec<(String, f32)>,
}

fn read(path: &Path, buf: &mut String) -> bool {
    use std::io::Read;
    buf.clear();
    fs::File::open(path)
        .and_then(|mut f| f.read_to_string(buf))
        .is_ok()
}

/// Reads the resource files under `proc` and `sys` (the real `/proc` and
/// `/sys`, or fixture directories).
pub struct ResSampler {
    proc_root: PathBuf,
    sys_root: PathBuf,
    cpu_prev: HashMap<String, CpuTimes>,
    net_prev: HashMap<String, (u64, u64)>,
    disk_prev: HashMap<String, (u64, u64)>,
    disk_ok: HashMap<String, bool>,
    last: Option<Instant>,
    buf: String,
}

impl ResSampler {
    pub fn new(proc_root: PathBuf, sys_root: PathBuf) -> ResSampler {
        ResSampler {
            proc_root,
            sys_root,
            cpu_prev: HashMap::new(),
            net_prev: HashMap::new(),
            disk_prev: HashMap::new(),
            disk_ok: HashMap::new(),
            last: None,
            buf: String::new(),
        }
    }

    pub fn system() -> ResSampler {
        ResSampler::new("/proc".into(), "/sys".into())
    }

    /// Forget the counters: the next sample reports zero rates.
    pub fn reset(&mut self) {
        self.cpu_prev.clear();
        self.net_prev.clear();
        self.disk_prev.clear();
        self.last = None;
    }

    /// CPU, memory and load only (what the status bar needs).
    pub fn summary(&mut self) -> Summary {
        let mut s = Summary::default();
        if read(&self.proc_root.join("stat"), &mut self.buf) {
            for (name, t) in parse_proc_stat(&self.buf) {
                if name == "cpu" {
                    s.cpu = self.cpu_prev.get(&name).map_or(0.0, |p| cpu_busy(*p, t));
                    self.cpu_prev.insert(name, t);
                }
            }
        }
        if read(&self.proc_root.join("meminfo"), &mut self.buf) {
            s.mem = parse_meminfo(&self.buf);
        }
        if read(&self.proc_root.join("loadavg"), &mut self.buf) {
            s.load = parse_loadavg(&self.buf);
        }
        s
    }

    /// Everything, with rates since the previous call.
    pub fn sample(&mut self) -> Resources {
        let now = Instant::now();
        let dt = self.last.map_or(0.0, |t| (now - t).as_secs_f64());
        self.last = Some(now);
        let mut r = Resources::default();
        // CPU: the summary reads the total line; per-core lines here.
        if read(&self.proc_root.join("stat"), &mut self.buf) {
            for (name, t) in parse_proc_stat(&self.buf) {
                let busy = self.cpu_prev.get(&name).map_or(0.0, |p| cpu_busy(*p, t));
                if name == "cpu" {
                    r.summary.cpu = busy;
                } else {
                    r.cores.push(busy);
                }
                self.cpu_prev.insert(name, t);
            }
        }
        if read(&self.proc_root.join("meminfo"), &mut self.buf) {
            r.summary.mem = parse_meminfo(&self.buf);
        }
        if read(&self.proc_root.join("loadavg"), &mut self.buf) {
            r.summary.load = parse_loadavg(&self.buf);
        }
        if read(&self.proc_root.join("net/dev"), &mut self.buf) {
            for (name, rx, tx) in parse_net_dev(&self.buf) {
                let (prx, ptx) = self.net_prev.get(&name).copied().unwrap_or((rx, tx));
                r.nets.push((
                    name.clone(),
                    counter_rate(prx, rx, dt),
                    counter_rate(ptx, tx, dt),
                ));
                self.net_prev.insert(name, (rx, tx));
            }
            retain_names(&mut self.net_prev, &r.nets);
        }
        if read(&self.proc_root.join("diskstats"), &mut self.buf) {
            let (sys, ok) = (&self.sys_root, &mut self.disk_ok);
            let mut is_disk = |n: &str| {
                *ok.entry(n.to_string()).or_insert_with(|| {
                    !n.starts_with("loop")
                        && !n.starts_with("ram")
                        && sys.join("block").join(n).exists()
                })
            };
            for (name, rd, wr) in parse_diskstats(&self.buf, &mut is_disk) {
                let (prd, pwr) = self.disk_prev.get(&name).copied().unwrap_or((rd, wr));
                r.disks.push((
                    name.clone(),
                    counter_rate(prd, rd, dt),
                    counter_rate(pwr, wr, dt),
                ));
                self.disk_prev.insert(name, (rd, wr));
            }
            retain_names(&mut self.disk_prev, &r.disks);
            retain_names(&mut self.disk_ok, &r.disks);
        }
        r.gpus = self.gpus();
        r.temps = self.temps();
        r
    }

    /// amdgpu exposes `gpu_busy_percent`. ROT-GAP(monitor-gpu-fdinfo):
    /// i915/xe/nouveau/NVIDIA expose no such file; their busy time would
    /// have to come from DRM fdinfo of every client.
    fn gpus(&mut self) -> Vec<(String, f32)> {
        let mut out = Vec::new();
        let Ok(dir) = fs::read_dir(self.sys_root.join("class/drm")) else {
            return out;
        };
        let mut cards: Vec<PathBuf> = dir
            .flatten()
            .filter(|e| {
                let n = e.file_name();
                let n = n.to_string_lossy();
                n.starts_with("card") && n[4..].chars().all(|c| c.is_ascii_digit())
            })
            .map(|e| e.path())
            .collect();
        cards.sort();
        for c in cards {
            let dev = c.join("device");
            if read(&dev.join("gpu_busy_percent"), &mut self.buf)
                && let Ok(p) = self.buf.trim().parse::<f32>()
            {
                let driver = fs::read_link(dev.join("driver"))
                    .ok()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_default();
                let card = c
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                out.push((format!("{card} {driver}").trim().to_string(), p));
            }
        }
        out
    }

    fn temps(&mut self) -> Vec<(String, f32)> {
        let mut out = Vec::new();
        let Ok(dir) = fs::read_dir(self.sys_root.join("class/hwmon")) else {
            return out;
        };
        let mut mons: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
        mons.sort();
        for m in mons {
            let chip = if read(&m.join("name"), &mut self.buf) {
                self.buf.trim().to_string()
            } else {
                continue;
            };
            let Ok(files) = fs::read_dir(&m) else {
                continue;
            };
            let mut inputs: Vec<String> = files
                .flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    (n.starts_with("temp") && n.ends_with("_input")).then_some(n)
                })
                .collect();
            inputs.sort();
            for f in inputs {
                if !read(&m.join(&f), &mut self.buf) {
                    continue;
                }
                let Some(t) = parse_milli(&self.buf) else {
                    continue;
                };
                let stem = f.trim_end_matches("_input");
                let label = if read(&m.join(format!("{stem}_label")), &mut self.buf) {
                    self.buf.trim().to_string()
                } else {
                    stem.to_string()
                };
                out.push((format!("{chip} {label}"), t));
            }
        }
        out
    }
}

// ── what the Resources tab shows ─────────────────────────────────────────

/// One line of the Resources tab: a section head, or a name with an
/// optional meter fill and a value text.
#[derive(Clone, Debug, PartialEq)]
pub struct RRow {
    /// Identity: the tab keeps its widgets while the keys stay the same.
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

/// Forget devices that are not in the current sample (unplugged, torn down),
/// so the per-device maps stay as small as the device list.
fn retain_names<V>(map: &mut HashMap<String, V>, current: &[(String, f64, f64)]) {
    map.retain(|k, _| current.iter().any(|(n, ..)| n == k));
}

/// Rates are drawn against the largest value seen for that device (never
/// below 1 MiB/s), which decays slowly.
const MIN_PEAK: f64 = 1024.0 * 1024.0;

fn scaled(peaks: &mut HashMap<String, f64>, key: &str, now: f64) -> f32 {
    let p = peaks.entry(key.to_string()).or_insert(MIN_PEAK);
    *p = (*p * 0.97).max(now).max(MIN_PEAK);
    (now / *p) as f32
}

pub fn resource_rows(r: &Resources, peaks: &mut HashMap<String, f64>) -> Vec<RRow> {
    use rot_core::fmt::{kib, rate};
    // Peaks of devices that left the sample are dropped.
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
    if !r.gpus.is_empty() {
        v.push(head("GPU"));
        for (n, busy) in &r.gpus {
            v.push(line(
                format!("gpu:{n}"),
                n,
                Some(busy / 100.0),
                format!("{busy:.0} % busy"),
            ));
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

/// The status bar text.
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

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "cpu  100 0 50 800 50 0 0 0 0 0\n\
cpu0 60 0 20 400 20 0 0 0 0 0\n\
cpu1 40 0 30 400 30 0 0 0 0 0\n\
intr 1234\nctxt 99\n";

    #[test]
    fn device_maps_forget_devices_that_left() {
        let mut m: HashMap<String, (u64, u64)> = HashMap::new();
        m.insert("eth0".into(), (1, 1));
        m.insert("veth9".into(), (1, 1));
        retain_names(&mut m, &[("eth0".to_string(), 0.0, 0.0)]);
        assert_eq!(m.keys().collect::<Vec<_>>(), ["eth0"]);

        let r = Resources {
            nets: vec![("eth0".into(), 1.0, 1.0)],
            ..Default::default()
        };
        let mut peaks = HashMap::new();
        peaks.insert("net:eth0".to_string(), 5.0);
        peaks.insert("net:veth9".to_string(), 5.0);
        peaks.insert("disk:sdz".to_string(), 5.0);
        resource_rows(&r, &mut peaks);
        assert_eq!(peaks.len(), 1);
        assert!(peaks.contains_key("net:eth0"));
    }

    #[test]
    fn proc_stat_lines_and_busy_percentage() {
        let v = parse_proc_stat(STAT);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].0, "cpu");
        assert_eq!(
            v[0].1,
            CpuTimes {
                total: 1000,
                idle: 850
            }
        );
        let later = CpuTimes {
            total: 1200,
            idle: 900,
        };
        // 200 ticks passed, 50 of them idle: 75 % busy.
        assert!((cpu_busy(v[0].1, later) - 75.0).abs() < 1e-4);
        assert_eq!(cpu_busy(later, later), 0.0);
        // A counter that went backwards never gives a negative or >100 value.
        assert_eq!(cpu_busy(later, v[0].1), 0.0);
    }

    #[test]
    fn meminfo_and_loadavg() {
        let m = parse_meminfo(
            "MemTotal:       16000000 kB\nMemFree: 1 kB\nMemAvailable:   12000000 kB\n\
SwapTotal:       2000000 kB\nSwapFree:        500000 kB\n",
        );
        assert_eq!(m.total_kb, 16_000_000);
        assert_eq!(m.used_kb(), 4_000_000);
        assert_eq!(m.swap_used_kb(), 1_500_000);
        assert_eq!(
            parse_loadavg("0.52 0.40 0.31 1/500 1234\n"),
            [0.52, 0.40, 0.31]
        );
    }

    #[test]
    fn net_dev_skips_loopback_and_headers() {
        let t = "Inter-|   Receive                                                |  Transmit\n \
face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    \
lo: 1000 10 0 0 0 0 0 0 1000 10 0 0 0 0 0 0\n  \
eth0: 123456 100 0 0 0 0 0 0 654321 90 0 0 0 0 0 0\n";
        assert_eq!(
            parse_net_dev(t),
            vec![("eth0".to_string(), 123_456, 654_321)]
        );
    }

    #[test]
    fn diskstats_uses_512_byte_sectors_and_the_filter() {
        let t = "   8       0 sda 100 0 2000 50 200 0 4000 80 0 90 130\n   \
8       1 sda1 90 0 1800 40 190 0 3900 70 0 80 110\n   \
7       0 loop0 5 0 10 0 0 0 0 0 0 1 1\n";
        let v = parse_diskstats(t, &mut |n| n == "sda");
        assert_eq!(v, vec![("sda".to_string(), 2000 * 512, 4000 * 512)]);
    }

    #[test]
    fn rows_keep_their_keys_and_scale_rates() {
        let mut r = Resources {
            cores: vec![10.0, 90.0],
            nets: vec![("eth0".into(), 512.0 * 1024.0, 0.0)],
            gpus: vec![("card0 amdgpu".into(), 40.0)],
            temps: vec![("k10temp Tctl".into(), 55.5)],
            ..Resources::default()
        };
        r.summary.mem = MemInfo {
            total_kb: 1000,
            available_kb: 750,
            swap_total_kb: 0,
            swap_free_kb: 0,
        };
        let mut peaks = HashMap::new();
        let rows = resource_rows(&r, &mut peaks);
        let keys: Vec<&str> = rows.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "#CPU",
                "cpu",
                "cpu0",
                "cpu1",
                "#Memory",
                "ram",
                "load",
                "#Network",
                "net:eth0",
                "#GPU",
                "gpu:card0 amdgpu",
                "#Temperatures",
                "temp:k10temp Tctl"
            ]
        );
        assert_eq!(rows[5].frac, Some(0.25));
        assert_eq!(
            rows[8].frac,
            Some(0.5),
            "512 KiB/s against the 1 MiB/s floor"
        );
        assert!(rows[12].value.starts_with("55.5"));
        // Same structure next time: same keys.
        let again: Vec<String> = resource_rows(&r, &mut peaks)
            .into_iter()
            .map(|x| x.key)
            .collect();
        assert_eq!(again, keys);
    }

    #[test]
    fn status_line_names_cpu_memory_and_load() {
        let s = Summary {
            cpu: 12.4,
            mem: MemInfo {
                total_kb: 2048,
                available_kb: 1024,
                ..MemInfo::default()
            },
            load: [0.5, 0.25, 0.125],
        };
        let t = status_text(&s, Some(7));
        assert!(
            t.starts_with("CPU 12 %   Memory 1.0 MiB of 2.0 MiB (50 %)"),
            "{t}"
        );
        assert!(
            t.ends_with("Load 0.50 0.25 0.12   7 processes") || t.contains("Load 0.50 0.25 0.1"),
            "{t}"
        );
    }

    #[test]
    fn rates_survive_counter_resets() {
        assert_eq!(counter_rate(100, 1100, 2.0), 500.0);
        assert_eq!(counter_rate(1100, 100, 2.0), 0.0);
        assert_eq!(counter_rate(1, 2, 0.0), 0.0);
        assert_eq!(parse_milli("45500\n"), Some(45.5));
        assert_eq!(parse_milli("x"), None);
    }
}
