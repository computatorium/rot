//! Pure bar logic: tag display, module layout with elision, clock timing.
//! No Wayland, no D-Bus, no clock reads: everything is testable.

use std::time::Duration;

/// How a segment is coloured (mapped to theme tokens when drawn).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Muted,
    /// Monochrome inversion (active tag).
    Inverted,
    Urgent,
    Warning,
    Critical,
}

/// What a click or scroll on a segment means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Tag `index` (position in the output's workspace list).
    Tag(usize),
    Title,
    Clock,
    Battery,
    Volume,
    Network,
    /// Tray item `index` (position in the model's item list).
    Tray(usize),
}

/// One cell of the bar before layout.
#[derive(Clone, Debug, PartialEq)]
pub struct Seg {
    pub target: Target,
    pub text: String,
    pub tone: Tone,
    /// May be elided to make room (the window title).
    pub elastic: bool,
}

/// A laid-out cell: logical x and width (padding included).
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub target: Target,
    pub tone: Tone,
    pub text: String,
    pub x: f32,
    pub w: f32,
}

/// A workspace as the bar sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ws {
    pub name: String,
    pub active: bool,
    pub urgent: bool,
    pub hidden: bool,
}

/// Cells for the tags module: active and occupied tags (hidden ones are
/// skipped unless active or urgent). `index` stays the position in `ws`.
pub fn tag_segs(ws: &[Ws]) -> Vec<Seg> {
    ws.iter()
        .enumerate()
        .filter(|(_, w)| !w.hidden || w.active || w.urgent)
        .map(|(i, w)| Seg {
            target: Target::Tag(i),
            text: if w.name.is_empty() {
                (i + 1).to_string()
            } else {
                w.name.clone()
            },
            tone: if w.active {
                Tone::Inverted
            } else if w.urgent {
                Tone::Urgent
            } else {
                Tone::Normal
            },
            elastic: false,
        })
        .collect()
}

/// The workspace a scroll step moves to: the next (`+1`) or previous (`-1`)
/// shown tag, wrapping, starting from the active one. `None` when there is
/// nothing to move to.
pub fn scroll_target(ws: &[Ws], dir: i32) -> Option<usize> {
    let shown: Vec<usize> = ws
        .iter()
        .enumerate()
        .filter(|(_, w)| !w.hidden || w.active)
        .map(|(i, _)| i)
        .collect();
    if shown.len() < 2 {
        return None;
    }
    let cur = shown.iter().position(|&i| ws[i].active).unwrap_or(0);
    let n = shown.len() as i32;
    let next = (cur as i32 + dir.signum()).rem_euclid(n) as usize;
    Some(shown[next])
}

/// Shorten `text` with a trailing `…` so that `measure` of it fits `max`.
/// Returns the text unchanged when it fits, and an empty string when not
/// even the ellipsis fits.
pub fn elide(text: &str, max: f32, measure: &dyn Fn(&str) -> f32) -> String {
    if measure(text) <= max {
        return text.to_string();
    }
    let mut ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    ends.push(text.len());
    // Largest prefix (in chars) whose text + ellipsis fits.
    let (mut lo, mut hi) = (0usize, ends.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cand = format!("{}…", text[..ends[mid]].trim_end());
        if measure(&cand) <= max {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let cand = format!("{}…", text[..ends[lo]].trim_end());
    if measure(&cand) <= max {
        cand
    } else {
        String::new()
    }
}

struct Cell {
    seg: Seg,
    w: f32,
}

fn natural(group: &[Seg], pad: f32, measure: &dyn Fn(&str) -> f32) -> Vec<Cell> {
    group
        .iter()
        .map(|s| Cell {
            w: measure(&s.text) + 2.0 * pad,
            seg: s.clone(),
        })
        .collect()
}

fn total(cells: &[Cell]) -> f32 {
    cells.iter().map(|c| c.w).sum()
}

/// Take `over` logical pixels out of the elastic cells (elided text); an
/// elastic cell that cannot keep any text disappears.
fn shrink(cells: &mut Vec<Cell>, mut over: f32, pad: f32, measure: &dyn Fn(&str) -> f32) {
    for c in cells.iter_mut().filter(|c| c.seg.elastic) {
        if over <= 0.0 {
            break;
        }
        let want = (c.w - over).max(0.0);
        let text = elide(&c.seg.text, want - 2.0 * pad, measure);
        let nw = if text.is_empty() {
            0.0
        } else {
            measure(&text) + 2.0 * pad
        };
        over -= c.w - nw;
        c.seg.text = text;
        c.w = nw;
    }
    cells.retain(|c| !(c.seg.elastic && c.seg.text.is_empty()));
}

/// Lay the three regions out in `width` logical pixels: left packed from
/// the left edge, right from the right edge, centre centred (pushed aside
/// when the sides need the room). Elastic cells elide first.
pub fn layout(
    width: f32,
    pad: f32,
    left: &[Seg],
    center: &[Seg],
    right: &[Seg],
    measure: &dyn Fn(&str) -> f32,
) -> Vec<Placed> {
    let mut l = natural(left, pad, measure);
    let mut c = natural(center, pad, measure);
    let mut r = natural(right, pad, measure);

    let ct = total(&c);
    let side = if c.is_empty() {
        None
    } else {
        Some(((width - ct) / 2.0).max(0.0))
    };
    match side {
        // Each side may use the space up to the centred block.
        Some(s) => {
            let over = total(&l) - s;
            if over > 0.0 {
                shrink(&mut l, over, pad, measure);
            }
            let over = total(&r) - s;
            if over > 0.0 {
                shrink(&mut r, over, pad, measure);
            }
        }
        None => {
            let over = total(&l) + total(&r) - width;
            if over > 0.0 {
                shrink(&mut l, over, pad, measure);
            }
            let over = total(&l) + total(&r) - width;
            if over > 0.0 {
                shrink(&mut r, over, pad, measure);
            }
        }
    }
    // The centre itself may be elastic if the whole bar is too narrow.
    let over = total(&l) + ct + total(&r) - width;
    if over > 0.0 && side.is_some() {
        shrink(&mut c, over, pad, measure);
    }

    let mut out = Vec::new();
    let mut x = 0.0;
    for cell in l {
        out.push(place(cell, &mut x));
    }
    let l_end = x;
    let r_total = total(&r);
    let c_total = total(&c);
    let mut cx = ((width - c_total) / 2.0).clamp(l_end, (width - r_total - c_total).max(l_end));
    for cell in c {
        out.push(place(cell, &mut cx));
    }
    let mut rx = width - r_total;
    for cell in r {
        out.push(place(cell, &mut rx));
    }
    out
}

fn place(c: Cell, x: &mut f32) -> Placed {
    let p = Placed {
        target: c.seg.target,
        tone: c.seg.tone,
        text: c.seg.text,
        x: *x,
        w: c.w,
    };
    *x += c.w;
    p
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
        match spec {
            Some('S' | 'T' | 's' | 'X' | 'r' | 'c' | '+') => return true,
            Some('%') | None => {}
            Some(_) => {}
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

/// Format Unix time in the local time zone with strftime. Empty on error.
pub fn format_local(fmt: &str, unix: i64) -> String {
    let Ok(cfmt) = std::ffi::CString::new(fmt) else {
        return String::new();
    };
    let t: libc::time_t = unix as libc::time_t;
    // SAFETY: `tm` is plain data that localtime_r fills; strftime writes at
    // most `buf.len()` bytes and the format is NUL-terminated.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        let mut buf = [0u8; 256];
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), cfmt.as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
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

    /// 1 logical px per char.
    fn m(s: &str) -> f32 {
        s.chars().count() as f32
    }

    fn seg(t: Target, text: &str, elastic: bool) -> Seg {
        Seg {
            target: t,
            text: text.into(),
            tone: Tone::Normal,
            elastic,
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
        let s = tag_segs(&list);
        let shown: Vec<(&Target, &str, Tone)> =
            s.iter().map(|s| (&s.target, &*s.text, s.tone)).collect();
        assert_eq!(
            shown,
            vec![
                (&Target::Tag(0), "1", Tone::Inverted),
                (&Target::Tag(2), "web", Tone::Urgent),
                (&Target::Tag(3), "4", Tone::Normal),
                (&Target::Tag(4), "5", Tone::Urgent),
            ]
        );
        // Active + urgent: inverted wins.
        assert_eq!(
            tag_segs(&[ws("a", true, true, false)])[0].tone,
            Tone::Inverted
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
    fn elision_fits_and_keeps_whole_text_when_it_can() {
        assert_eq!(elide("hello", 5.0, &m), "hello");
        assert_eq!(elide("hello world", 8.0, &m), "hello w…");
        assert_eq!(elide("hello world", 1.0, &m), "…");
        assert_eq!(elide("hello world", 0.5, &m), "");
        // Multi-byte characters are cut on char boundaries.
        assert_eq!(elide("ääääää", 4.0, &m), "äää…");
        // Trailing space before the ellipsis is dropped.
        assert_eq!(elide("ab cd", 4.0, &m), "ab…");
    }

    #[test]
    fn regions_pack_to_their_edges_and_the_centre_is_centred() {
        let l = [
            seg(Target::Tag(0), "1", false),
            seg(Target::Tag(1), "2", false),
        ];
        let c = [seg(Target::Clock, "12:00", false)];
        let r = [seg(Target::Battery, "bat 80%", false)];
        let p = layout(100.0, 1.0, &l, &c, &r, &m);
        assert_eq!(p.len(), 4);
        assert_eq!((p[0].x, p[0].w), (0.0, 3.0));
        assert_eq!((p[1].x, p[1].w), (3.0, 3.0));
        // centre: width 7 → x = 46.5
        assert_eq!((p[2].x, p[2].w), (46.5, 7.0));
        // right: 9 wide, flush right
        assert_eq!((p[3].x, p[3].w), (91.0, 9.0));
    }

    #[test]
    fn the_title_elides_to_stay_clear_of_the_centred_clock() {
        let l = [
            seg(Target::Tag(0), "1", false),
            seg(Target::Title, "a very long window title indeed", true),
        ];
        let c = [seg(Target::Clock, "12:00", false)];
        let p = layout(60.0, 1.0, &l, &c, &[], &m);
        let title = &p[1];
        assert_eq!(title.target, Target::Title);
        let clock = &p[2];
        assert!(title.x + title.w <= clock.x + 0.001, "{title:?} {clock:?}");
        assert!(title.text.ends_with('…'));
        // Everything stays inside the bar.
        assert!(clock.x + clock.w <= 60.0);
    }

    #[test]
    fn an_elastic_cell_with_no_room_disappears() {
        let l = [
            seg(Target::Tag(0), "1234567890", false),
            seg(Target::Title, "title", true),
        ];
        let p = layout(12.0, 1.0, &l, &[], &[], &m);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].target, Target::Tag(0));
    }

    #[test]
    fn the_centre_yields_to_a_wide_left_region() {
        let l = [seg(Target::Tag(0), "aaaaaaaaaaaaaaaa", false)];
        let c = [seg(Target::Clock, "12:00", false)];
        let p = layout(30.0, 0.0, &l, &c, &[], &m);
        assert_eq!(p[1].x, 16.0);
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
        // Sum lands on a minute.
        let d = next_wake(t, 250_000_000, false);
        assert_eq!((t as f64 + 0.25 + d.as_secs_f64()) % 60.0, 0.0);
    }

    #[test]
    fn local_formatting_handles_literals_and_errors() {
        assert_eq!(format_local("abc", 0), "abc");
        assert_eq!(format_local("%Y", 86_400 * 366).len(), 4);
        assert_eq!(format_local("bad\0", 0), "");
    }
}
