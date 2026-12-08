use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Clear, Widget};

use crate::install::app::{App, Overlay, Screen};
use crate::install::ui::boxed;
use crate::install::ui::text::{pad, tail_fit, width, wrap};
use crate::install::ui::theme::Tone;

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

const HELP: &str = "Tab, Down       next item
Shift-Tab, Up   previous item
Enter, Space    choose or toggle
Left, Right     change a cycling value
PgUp, PgDn      scroll
Esc             back; nothing is lost
n               next page
r               detect hardware and disks again
/, d            filter software, restore a group's default
F2, Ctrl-Z      shell; exit returns here
q, Ctrl-Q       quit

In text fields, keys type; Tab or Enter leaves the field.

detected  derived from this computer
default   Rot's default
changed   your choice";

pub fn draw(f: &mut Frame<'_>, app: &mut App) -> Option<(u16, u16)> {
    let area = f.area();
    let th = app.th;
    let buf = f.buffer_mut();
    if let Some(b) = &app.busy {
        let r = centered(area, 72, 14);
        Clear.render(r, buf);
        let inner = boxed(buf, r, &b.title, th);
        let h = inner.height.saturating_sub(2) as usize;
        let mut lines: Vec<String> = Vec::new();
        for l in &b.lines {
            lines.extend(wrap(l, inner.width as usize));
        }
        let start = lines.len().saturating_sub(h);
        for (i, l) in lines[start..].iter().enumerate() {
            buf.set_stringn(
                inner.x,
                inner.y + i as u16,
                l,
                inner.width as usize,
                th.dim(),
            );
        }
        if lines.is_empty() {
            buf.set_stringn(
                inner.x,
                inner.y,
                "Working...",
                inner.width as usize,
                th.dim(),
            );
        }
        let hint = if b.cancellable {
            "Esc cancels"
        } else {
            "Please wait"
        };
        buf.set_stringn(
            inner.x,
            inner.bottom() - 1,
            hint,
            inner.width as usize,
            th.key(),
        );
        return None;
    }
    let mut picker_scroll = None;
    let ov = app.overlay.as_ref()?;
    let cursor = match ov {
        Overlay::Help => {
            let mut text = format!(
                "{HELP}\n\nNothing is written before you confirm on the review page. Log: {}",
                app.log.path().display()
            );
            if app.screen != Screen::Install {
                text.push_str("\n\n");
                text.push_str(app.intro(app.screen));
            }
            let w = (area.width.saturating_sub(4)).min(78);
            let lines = wrap(&text, w.saturating_sub(2) as usize);
            let r = centered(
                area,
                w,
                (lines.len() as u16 + 2).min(area.height.saturating_sub(2)),
            );
            Clear.render(r, buf);
            let inner = boxed(buf, r, "Help", th);
            for (i, l) in lines.iter().take(inner.height as usize).enumerate() {
                buf.set_stringn(
                    inner.x,
                    inner.y + i as u16,
                    l,
                    inner.width as usize,
                    th.normal(),
                );
            }
            None
        }
        Overlay::Message(m) => {
            let w = (area.width.saturating_sub(4)).min(76);
            let lines = wrap(&m.body, w.saturating_sub(2) as usize);
            let h = (lines.len() as u16 + 4).min(area.height.saturating_sub(2));
            let r = centered(area, w, h);
            Clear.render(r, buf);
            let inner = boxed(buf, r, &m.title, th);
            let body_h = inner.height.saturating_sub(2) as usize;
            for (i, l) in lines.iter().take(body_h).enumerate() {
                buf.set_stringn(
                    inner.x,
                    inner.y + i as u16,
                    l,
                    inner.width as usize,
                    th.tone(m.tone),
                );
            }
            if lines.len() > body_h {
                buf.set_stringn(
                    inner.x,
                    inner.y + body_h as u16,
                    "(the full text is in the log)",
                    inner.width as usize,
                    th.dim(),
                );
            }
            buf.set_stringn(
                inner.x,
                inner.bottom() - 1,
                "Enter: close",
                inner.width as usize,
                th.key(),
            );
            None
        }
        Overlay::Confirm(c) => {
            let w = (area.width.saturating_sub(4)).min(80);
            let tw = w.saturating_sub(2) as usize;
            let mut body: Vec<(String, Tone)> = Vec::new();
            for (t, tone) in &c.body {
                for l in wrap(t, tw) {
                    body.push((l, *tone));
                }
            }
            let extra = if c.typed.is_some() { 4 } else { 2 };
            let h = (body.len() as u16 + extra + 2).min(area.height.saturating_sub(2));
            let r = centered(area, w, h);
            Clear.render(r, buf);
            let inner = boxed(buf, r, &c.title, th);
            let body_h = inner.height.saturating_sub(extra) as usize;
            // Keep the end of long bodies visible: it names the disks.
            let skip = body.len().saturating_sub(body_h);
            if skip > 0 && body_h > 0 {
                buf.set_stringn(
                    inner.x,
                    inner.y,
                    "(scrolled: see the review page for everything)",
                    tw,
                    th.dim(),
                );
            }
            let shown = if skip > 0 {
                body_h.saturating_sub(1)
            } else {
                body_h
            };
            let first = body.len().saturating_sub(shown);
            let off = u16::from(skip > 0);
            for (i, (l, tone)) in body[first..].iter().enumerate() {
                buf.set_stringn(inner.x, inner.y + off + i as u16, l, tw, th.tone(*tone));
            }
            let mut cursor = None;
            let mut y = inner.bottom().saturating_sub(extra);
            if let Some((want, got)) = &c.typed {
                y += 1;
                let prompt = format!("Type {want} to confirm: ");
                buf.set_stringn(inner.x, y, &prompt, tw, th.bold());
                let px = inner.x + width(&prompt) as u16;
                let room = inner.right().saturating_sub(px).saturating_sub(1) as usize;
                let (vis, _) = tail_fit(got.as_str(), room.max(1));
                buf.set_stringn(px, y, pad(&vis, room), room, th.focus());
                cursor = Some((px + width(&vis) as u16, y));
                y += 1;
            }
            let ok = c
                .typed
                .as_ref()
                .is_none_or(|(want, got)| got.as_str() == want.as_str());
            let keys = if c.typed.is_some() {
                format!("Enter: {}   Esc: {}", c.yes, c.no)
            } else {
                format!("Enter/y: {}   Esc/n: {}", c.yes, c.no)
            };
            buf.set_stringn(
                inner.x,
                (y + 1).min(inner.bottom() - 1),
                &keys,
                tw,
                if ok { th.key() } else { th.dim() },
            );
            cursor
        }
        Overlay::Picker(p) => {
            let w = (area.width.saturating_sub(4)).min(90);
            let h = area.height.saturating_sub(2);
            let r = centered(area, w, h);
            Clear.render(r, buf);
            let inner = boxed(buf, r, &p.title, th);
            let tw = inner.width as usize;
            let prompt = "Search: ";
            buf.set_stringn(inner.x, inner.y, prompt, tw, th.bold());
            let px = inner.x + width(prompt) as u16;
            let room = inner.right().saturating_sub(px).saturating_sub(1) as usize;
            let (vis, _) = tail_fit(p.filter.as_str(), room.max(1));
            buf.set_stringn(px, inner.y, &vis, room, th.normal());
            let cursor = Some((px + width(&vis) as u16, inner.y));
            let mut note_lines = Vec::new();
            if !p.note.is_empty() {
                note_lines = wrap(&p.note, tw);
            }
            let list_top = inner.y + 2;
            let list_h = (inner.height as usize)
                .saturating_sub(2)
                .saturating_sub(note_lines.len());
            let matches = p.matches();
            if matches.is_empty() {
                let msg = if p.free && !p.filter.is_empty() {
                    "No match. Enter uses what you typed."
                } else {
                    "No match."
                };
                buf.set_stringn(inner.x, list_top, msg, tw, th.dim());
            }
            let sel = p.sel.min(matches.len().saturating_sub(1));
            let mut scroll = p.scroll.min(matches.len().saturating_sub(1));
            if sel < scroll {
                scroll = sel;
            } else if list_h > 0 && sel >= scroll + list_h {
                scroll = sel + 1 - list_h;
            }
            let swatches = !th.plain && p.entries.iter().any(|e| !e.swatch.is_empty());
            let value_w = if swatches {
                p.entries
                    .iter()
                    .map(|e| e.value.chars().count())
                    .max()
                    .unwrap_or(0)
                    .min(tw / 3)
            } else {
                0
            };
            for (row, &idx) in matches.iter().skip(scroll).take(list_h).enumerate() {
                let e = &p.entries[idx];
                let focused = scroll + row == sel;
                let lead = if focused { "> " } else { "  " };
                let value = if e.value.is_empty() {
                    "(none)"
                } else {
                    e.value.as_str()
                };
                let y = list_top + row as u16;
                let style = if focused { th.focus() } else { th.normal() };
                let (mut x, _) =
                    buf.set_stringn(inner.x, y, format!("{lead}{value:<value_w$}"), tw, style);
                if swatches {
                    let cell = if e.swatch.len() == 1 { "    " } else { " " };
                    x = buf.set_stringn(x, y, " ", 1, style).0;
                    for &(r, g, b) in &e.swatch {
                        if (x - inner.x) as usize + cell.len() >= tw {
                            break;
                        }
                        x = buf
                            .set_stringn(
                                x,
                                y,
                                cell,
                                cell.len(),
                                Style::default().bg(Color::Rgb(r, g, b)),
                            )
                            .0;
                    }
                }
                if !e.detail.is_empty() {
                    let used = (x - inner.x) as usize;
                    if used + 3 < tw {
                        buf.set_stringn(
                            x,
                            y,
                            format!("  {}", e.detail),
                            tw - used,
                            if focused { style } else { th.dim() },
                        );
                    }
                }
            }
            for (i, l) in note_lines.iter().enumerate() {
                buf.set_stringn(
                    inner.x,
                    inner.bottom() - note_lines.len() as u16 + i as u16,
                    l,
                    tw,
                    th.tone(Tone::Warn),
                );
            }
            picker_scroll = Some(scroll);
            cursor
        }
    };
    if let (Some(s), Some(Overlay::Picker(p))) = (picker_scroll, &mut app.overlay) {
        p.scroll = s;
    }
    cursor
}
