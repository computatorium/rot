//! Pure bar logic: which tags show and how, how a battery level reads,
//! clock text and timing. No Wayland, no D-Bus, no clock reads: everything
//! is testable.

use std::time::Duration;

use jiff::Zoned;
use rot_core::locale;

use crate::config;
use crate::sys::{Battery, BatteryState};

/// A workspace as the bar sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ws {
    pub name: String,
    pub active: bool,
    pub urgent: bool,
    pub hidden: bool,
}

/// How a tag button reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagState {
    Normal,
    /// The shown workspace: monochrome inversion.
    Active,
    Urgent,
}

/// One tag button: `index` is the position in the output's workspace list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub index: usize,
    pub name: String,
    pub state: TagState,
}

/// The tags to show: active and occupied workspaces (hidden ones are
/// skipped unless active or urgent), unnamed ones by their position.
pub fn tags(ws: &[Ws]) -> Vec<Tag> {
    ws.iter()
        .enumerate()
        .filter(|(_, w)| !w.hidden || w.active || w.urgent)
        .map(|(index, w)| Tag {
            index,
            name: if w.name.is_empty() {
                (index + 1).to_string()
            } else {
                w.name.clone()
            },
            state: if w.active {
                TagState::Active
            } else if w.urgent {
                TagState::Urgent
            } else {
                TagState::Normal
            },
        })
        .collect()
}

/// The workspace a scroll step moves to: the next (`+1`) or previous (`-1`)
/// shown tag, wrapping, starting from the active one. `None` when there is
/// nothing to move to.
pub fn scroll_target(ws: &[Ws], dir: i32) -> Option<usize> {
    let shown: Vec<(usize, &Ws)> = ws
        .iter()
        .enumerate()
        .filter(|(_, w)| !w.hidden || w.active)
        .collect();
    if shown.len() < 2 {
        return None;
    }
    let cur = shown.iter().position(|(_, w)| w.active).unwrap_or(0);
    let n = i32::try_from(shown.len()).ok()?;
    let next = (i32::try_from(cur).ok()? + dir.signum()).rem_euclid(n);
    shown.get(usize::try_from(next).ok()?).map(|(i, _)| *i)
}

/// How urgently a battery reading wants attention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warning,
    Critical,
}

/// A charging or full battery is fine at any percentage.
pub fn battery_level(b: &Battery, cfg: &config::Battery) -> Level {
    if matches!(b.state, BatteryState::Charging | BatteryState::Full) {
        Level::Normal
    } else if b.percent <= cfg.critical {
        Level::Critical
    } else if b.percent <= cfg.warning {
        Level::Warning
    } else {
        Level::Normal
    }
}

// ── clock ───────────────────────────────────────────────────────────────

/// Does a strftime format show seconds (so the clock needs a 1 s tick)?
pub fn format_has_seconds(fmt: &str) -> bool {
    let mut it = fmt.chars();
    while let Some(c) = it.next() {
        if c != '%' {
            continue;
        }
        // Skip flags and width (`%-S`, `%_3S`, `%E`/`%O` modifiers).
        let spec = it.by_ref().find(|c| !"-_0^#EO123456789".contains(*c));
        if matches!(spec, Some('S' | 'T' | 's' | 'X' | 'r' | 'c' | '+')) {
            return true;
        }
    }
    false
}

/// Time until the clock text can next change: the next minute boundary, or
/// the next second when the format shows seconds. `secs` is Unix time.
pub fn next_wake(secs: u64, nanos: u32, seconds: bool) -> Duration {
    let into = if seconds { 0 } else { secs % 60 };
    let elapsed = Duration::new(into, nanos);
    let period = Duration::from_secs(if seconds { 1 } else { 60 });
    period - elapsed
}

/// The clock text for an instant: the user's locale names over jiff's zone
/// rules.
pub fn clock_text(fmt: &str, at: &Zoned) -> String {
    locale::strftime(at, fmt)
}

