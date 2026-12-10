use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rot_base::stats::{self, Snapshot, Stat};

use crate::env::Env;

const PROC_START_FIELD: usize = 19;

const FULL_FRAME_US: u64 = 8_000;

const PARTIAL_FRAME_US: u64 = 1_000;

const INPUT_TO_COMMIT_US: u64 = 4_000;

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ROT_UI_STATS").is_some_and(|v| v == "1"))
}

pub(crate) fn frame(before: &Snapshot, full: bool) {
    if !enabled() {
        return;
    }
    let d = stats::snapshot().since(before);
    let used = d.get(Stat::LayoutUs) + d.get(Stat::PaintUs);
    let budget = if full {
        FULL_FRAME_US
    } else {
        PARTIAL_FRAME_US
    };
    if used > budget {
        eprintln!(
            "rot-ui: frame over budget ({used} us > {budget} us): {}",
            d.report()
        );
    }
}

pub(crate) fn input_to_commit(arrived: Instant) {
    let us = u64::try_from(arrived.elapsed().as_micros()).unwrap_or(u64::MAX);
    stats::add(Stat::InputToCommitUs, us);
    if enabled() && us > INPUT_TO_COMMIT_US {
        eprintln!("rot-ui: input to commit {us} us > {INPUT_TO_COMMIT_US} us");
    }
}

fn since_process_start() -> Option<Duration> {
    let stat =
        rot_sys::fsutil::read_capped(std::path::Path::new("/proc/self/stat"), 1 << 16).ok()?;
    let fields = stat.rsplit_once(')')?.1;
    let started: f64 = fields
        .split_whitespace()
        .nth(PROC_START_FIELD)?
        .parse()
        .ok()?;
    let uptime =
        rot_sys::fsutil::read_capped(std::path::Path::new("/proc/uptime"), 1 << 10).ok()?;
    let up: f64 = uptime.split_whitespace().next()?.parse().ok()?;
    let ticks = rot_sys::sysconf::clock_ticks() as f64;
    Duration::try_from_secs_f64(up - started / ticks).ok()
}

pub(crate) fn first_commit(app_id: &str, surface: &str, opened: Instant) {
    if !enabled() {
        return;
    }
    static FIRST: AtomicBool = AtomicBool::new(true);
    let open_ms = opened.elapsed().as_millis();
    let process_ms = FIRST
        .swap(false, Ordering::Relaxed)
        .then(since_process_start)
        .flatten()
        .map(|d| format!(" first_commit_ms={}", d.as_millis()))
        .unwrap_or_default();
    eprintln!(
        "rot-ui: startup app={app_id} surface={surface}{process_ms} open_to_commit_ms={open_ms}"
    );
}

fn memory() -> String {
    let status = rot_sys::fsutil::read_capped(std::path::Path::new("/proc/self/status"), 1 << 20)
        .unwrap_or_default();
    status
        .lines()
        .filter(|l| l.starts_with("VmRSS") || l.starts_with("RssAnon"))
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn summary() {
    if !enabled() {
        return;
    }
    let env = Env::current();
    let (glyphs, texts, images) = match (env.text.try_borrow(), env.images.try_borrow()) {
        (Ok(t), Ok(i)) => (t.cache_stats().bytes, t.text_cache_stats().bytes, i.bytes()),
        _ => (0, 0, 0),
    };
    eprintln!(
        "rot-ui: totals {}; caches: glyphs {glyphs} B, texts {texts} B, images {images} B; {}",
        stats::snapshot().report(),
        memory()
    );
}
