//! `ROT_UI_STATS=1`: per-frame budget reporting (core plan §4).
//!
//! The counters themselves ([`rot_base::stats`]) are always on; this only
//! decides what to print. Frames over budget are reported as they happen,
//! and a summary with the cache sizes and the process memory is printed
//! when the loop ends. Everything goes to stderr, prefixed `rot-ui:`.

use std::sync::OnceLock;

use rot_base::stats::{self, Snapshot, Stat};

use crate::env::Env;

/// Layout plus paint of a frame that repaints the whole window.
const FULL_FRAME_US: u64 = 8_000;
/// Layout plus paint of a frame that repaints part of it.
const PARTIAL_FRAME_US: u64 = 1_000;
/// Input event to commit.
const INPUT_TO_COMMIT_US: u64 = 4_000;

/// Whether reporting is on.
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ROT_UI_STATS").is_some_and(|v| v == "1"))
}

/// The compositor's clock, in milliseconds (wrapping like Wayland's event
/// timestamps).
fn now_ms() -> u32 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid, writable timespec for the call's duration.
    let ok = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0;
    if !ok {
        return 0;
    }
    (ts.tv_sec as u64)
        .wrapping_mul(1000)
        .wrapping_add(ts.tv_nsec as u64 / 1_000_000) as u32
}

/// A frame was committed; `before` is the counters when it started and
/// `full` says it repainted the whole surface.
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

/// A frame caused by the input event stamped `input_ms` was committed.
pub(crate) fn input_to_commit(input_ms: u32) {
    let us = u64::from(now_ms().wrapping_sub(input_ms)) * 1000;
    stats::add(Stat::InputToCommitUs, us);
    if enabled() && us > INPUT_TO_COMMIT_US {
        eprintln!("rot-ui: input to commit {us} us > {INPUT_TO_COMMIT_US} us");
    }
}

/// `VmRSS` and `RssAnon` of this process, in kB.
fn memory() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .filter(|l| l.starts_with("VmRSS") || l.starts_with("RssAnon"))
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Print the totals when the loop ends.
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
