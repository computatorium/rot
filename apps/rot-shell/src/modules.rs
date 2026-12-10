use std::time::Duration;

use jiff::Zoned;
use rot_core::locale;

use crate::config;
use crate::proto::TaskWin;
use crate::sys::{Battery, BatteryState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ws {
    pub name: String,
    pub active: bool,
    pub urgent: bool,
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagState {
    Normal,

    Active,
    Urgent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub index: usize,
    pub name: String,
    pub state: TagState,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warning,
    Critical,
}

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

pub fn battery_icon(b: &Battery) -> String {
    let step = (u32::from(b.percent.min(100)) + 5) / 10 * 10;
    match b.state {
        BatteryState::Charging => format!("battery-level-{step}-charging-symbolic"),
        BatteryState::Full => "battery-level-100-charged-symbolic".to_string(),
        _ => format!("battery-level-{step}-symbolic"),
    }
}

pub fn volume_icon(percent: u16, muted: bool) -> &'static str {
    match (muted, percent) {
        (true, _) | (_, 0) => "audio-volume-muted-symbolic",
        (_, 1..=33) => "audio-volume-low-symbolic",
        (_, 34..=66) => "audio-volume-medium-symbolic",
        _ => "audio-volume-high-symbolic",
    }
}

pub fn wifi_icon(signal: u8) -> &'static str {
    match signal {
        0..=19 => "network-wireless-signal-none-symbolic",
        20..=39 => "network-wireless-signal-weak-symbolic",
        40..=59 => "network-wireless-signal-ok-symbolic",
        60..=79 => "network-wireless-signal-good-symbolic",
        _ => "network-wireless-signal-excellent-symbolic",
    }
}

pub fn format_has_seconds(fmt: &str) -> bool {
    let mut it = fmt.chars();
    while let Some(c) = it.next() {
        if c != '%' {
            continue;
        }

        let spec = it.by_ref().find(|c| !"-_0^#EO123456789".contains(*c));
        if matches!(spec, Some('S' | 'T' | 's' | 'X' | 'r' | 'c' | '+')) {
            return true;
        }
    }
    false
}

pub fn next_wake(secs: u64, nanos: u32, seconds: bool) -> Duration {
    let into = if seconds { 0 } else { secs % 60 };
    let elapsed = Duration::new(into, nanos);
    let period = Duration::from_secs(if seconds { 1 } else { 60 });
    period - elapsed
}

pub fn clock_text(fmt: &str, at: &Zoned) -> String {
    locale::strftime(at, fmt)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskGroup {
    pub label: String,
    pub windows: Vec<usize>,
    pub lead: usize,
    pub active: bool,
    pub minimized: bool,
}

pub fn task_groups(wins: &[TaskWin]) -> Vec<TaskGroup> {
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    for (i, w) in wins.iter().enumerate() {
        match groups
            .iter_mut()
            .find(|(id, _)| !id.is_empty() && *id == w.app_id)
        {
            Some((_, members)) => members.push(i),
            None => groups.push((w.app_id.as_str(), vec![i])),
        }
    }
    groups
        .into_iter()
        .filter_map(|(_, windows)| {
            let shown = windows
                .iter()
                .copied()
                .find(|i| wins.get(*i).is_some_and(|w| w.active && !w.minimized));
            let lead = shown.or_else(|| windows.first().copied())?;
            let title = &wins.get(lead)?.title;
            let label = if windows.len() > 1 {
                format!("{title} ({})", windows.len())
            } else {
                title.clone()
            };
            let minimized = windows
                .iter()
                .all(|i| wins.get(*i).is_none_or(|w| w.minimized));
            Some(TaskGroup {
                label,
                windows,
                lead,
                active: shown.is_some(),
                minimized,
            })
        })
        .collect()
}
