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

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(name: &str, active: bool, urgent: bool, hidden: bool) -> Ws {
        Ws {
            name: name.into(),
            active,
            urgent,
            hidden,
        }
    }

    #[test]
    fn tags_show_active_occupied_and_urgent_but_skip_hidden() {
        let list = [
            ws("1", true, false, false),
            ws("2", false, false, true),
            ws("web", false, true, false),
            ws("", false, false, false),
            ws("5", false, true, true),
        ];
        let shown: Vec<(usize, String, TagState)> = tags(&list)
            .into_iter()
            .map(|t| (t.index, t.name, t.state))
            .collect();
        assert_eq!(
            shown,
            vec![
                (0, "1".to_string(), TagState::Active),
                (2, "web".to_string(), TagState::Urgent),
                (3, "4".to_string(), TagState::Normal),
                (4, "5".to_string(), TagState::Urgent),
            ]
        );
        // Active + urgent: inverted wins.
        assert_eq!(
            tags(&[ws("a", true, true, false)]).first().map(|t| t.state),
            Some(TagState::Active)
        );
    }

    #[test]
    fn scrolling_cycles_through_shown_tags_and_wraps() {
        let list = [
            ws("1", false, false, false),
            ws("2", false, false, true),
            ws("3", true, false, false),
        ];
        assert_eq!(scroll_target(&list, 1), Some(0));
        assert_eq!(scroll_target(&list, -1), Some(0));
        let three = [
            ws("1", false, false, false),
            ws("2", true, false, false),
            ws("3", false, false, false),
        ];
        assert_eq!(scroll_target(&three, 1), Some(2));
        assert_eq!(scroll_target(&three, -1), Some(0));
        assert_eq!(scroll_target(&[ws("1", true, false, false)], 1), None);
    }

    #[test]
    fn battery_levels_follow_the_thresholds_unless_charging() {
        let cfg = config::Battery::default();
        let b = |percent, state| Battery {
            percent,
            state,
            seconds: None,
        };
        let level = |p, s| battery_level(&b(p, s), &cfg);
        assert_eq!(level(50, BatteryState::Discharging), Level::Normal);
        assert_eq!(level(20, BatteryState::Discharging), Level::Warning);
        assert_eq!(level(10, BatteryState::Discharging), Level::Critical);
        assert_eq!(level(5, BatteryState::Charging), Level::Normal);
        assert_eq!(level(5, BatteryState::Full), Level::Normal);
    }

    #[test]
    fn seconds_detection_follows_strftime_specifiers() {
        assert!(!format_has_seconds("%a %d %b  %H:%M"));
        assert!(format_has_seconds("%H:%M:%S"));
        assert!(format_has_seconds("%T"));
        assert!(format_has_seconds("%-S"));
        assert!(format_has_seconds("%c"));
        assert!(!format_has_seconds("100%% %M"));
        assert!(!format_has_seconds("%%S"));
        assert!(!format_has_seconds("no specifiers S"));
    }

    #[test]
    fn the_clock_wakes_at_minute_boundaries_or_every_second() {
        // 12:00:20.25 → 39.75 s to 12:01:00.
        let t = 3600 * 12 + 20;
        assert_eq!(
            next_wake(t, 250_000_000, false),
            Duration::new(39, 750_000_000)
        );
        // Exactly on the boundary: a full minute.
        assert_eq!(next_wake(3600 * 12, 0, false), Duration::from_secs(60));
        // Just before the boundary.
        assert_eq!(
            next_wake(3600 * 12 + 59, 999_000_000, false),
            Duration::from_millis(1)
        );
        // Seconds formats tick on the second.
        assert_eq!(next_wake(t, 250_000_000, true), Duration::from_millis(750));
    }

    #[test]
    fn clock_text_is_the_locale_formatting_of_a_zoned_time() {
        let at = jiff::civil::date(2026, 12, 9)
            .at(7, 5, 0, 0)
            .in_tz("UTC")
            .unwrap();
        assert_eq!(clock_text("%Y-%m-%d %H:%M", &at), "2026-12-09 07:05");
        assert_eq!(clock_text("abc", &at), "abc");
    }
}
