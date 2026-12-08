pub mod form;
pub mod install;
pub mod overlay;
pub mod screens;
pub mod text;
pub mod theme;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Widget};

use crate::install::app::{Act, App, Screen};
use crate::install::probe::RunMode;
use crate::install::ui::form::{focusables, layout};
use crate::install::ui::text::{width, wrap};
use crate::install::ui::theme::{Theme, Tone};

pub const MIN_W: u16 = 40;
pub const MIN_H: u16 = 12;

pub fn boxed(buf: &mut Buffer, area: Rect, title: &str, th: Theme) -> Rect {
    let mut block = Block::bordered()
        .border_set(th.border_set())
        .border_style(th.border());
    if !title.is_empty() {
        block = block.title(Line::from(Span::styled(format!(" {title} "), th.heading())));
    }
    let inner = block.inner(area);
    block.render(area, buf);
    inner
}

pub fn paragraph(buf: &mut Buffer, area: Rect, text: &str, style: ratatui::style::Style) -> usize {
    let lines = wrap(text, area.width as usize);
    for (i, l) in lines.iter().take(area.height as usize).enumerate() {
        buf.set_stringn(area.x, area.y + i as u16, l, area.width as usize, style);
    }
    lines.len()
}

pub fn draw(f: &mut Frame<'_>, app: &mut App) {
    let area = f.area();
    let th = app.th;
    if area.width < MIN_W || area.height < MIN_H {
        let buf = f.buffer_mut();
        let msg = format!(
            "The terminal is too small ({}x{}). rot-install needs at least {MIN_W}x{MIN_H}. Enlarge the window or choose a smaller text size. Ctrl-Q quits.",
            area.width, area.height
        );
        paragraph(buf, area, &msg, th.normal());
        return;
    }

    let hint_lines = hint_lines(&hints(app), area.width as usize);
    let hint_h = hint_lines.len().min(2) as u16;
    let status_h = u16::from(app.status.is_some());
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(4),
        Constraint::Length(hint_h + status_h),
    ])
    .areas(area);

    let mut cursor: Option<(u16, u16)> = None;
    {
        let buf = f.buffer_mut();
        draw_header(buf, header, app);
        let [status_area, hint_area] =
            Layout::vertical([Constraint::Length(status_h), Constraint::Length(hint_h)])
                .areas(footer);
        if let Some((s, tone)) = &app.status {
            buf.set_stringn(
                status_area.x,
                status_area.y,
                s,
                status_area.width as usize,
                th.tone(*tone),
            );
        }
        for (i, l) in hint_lines.iter().take(hint_h as usize).enumerate() {
            buf.set_stringn(
                hint_area.x,
                hint_area.y + i as u16,
                l,
                hint_area.width as usize,
                th.dim(),
            );
        }

        let content = if area.width >= 80 {
            let [side, main] =
                Layout::horizontal([Constraint::Length(22), Constraint::Min(30)]).areas(body);
            draw_sidebar(buf, side, app);
            main
        } else {
            body
        };

        if app.screen == Screen::Install {
            install::draw(buf, content, app);
        } else if app.ready {
            cursor = draw_form(buf, content, app);
        } else {
            let inner = boxed(buf, content, "Rot installer", th);
            paragraph(buf, inner, "Detecting hardware and disks...", th.dim());
        }
    }

    if let Some(c) = overlay::draw(f, app) {
        cursor = Some(c);
    } else if app.overlay.is_some() || app.busy.is_some() {
        cursor = None;
    }
    if let Some(pos) = cursor {
        f.set_cursor_position(pos);
    }
}

fn draw_header(buf: &mut Buffer, area: Rect, app: &App) {
    let th = app.th;
    let left = format!(" Rot {} installer", app.catalog.release.version);
    let mut right = app.screen.title().to_string();
    if app.dry_run {
        right.push_str("  (dry run)");
    }
    right.push(' ');
    let style = th.focus();
    buf.set_style(area, style);
    buf.set_stringn(area.x, area.y, &left, area.width as usize, style);
    let rw = width(&right) as u16;
    if width(&left) as u16 + rw + 2 <= area.width {
        buf.set_stringn(area.right() - rw, area.y, &right, rw as usize, style);
    }
}

fn draw_sidebar(buf: &mut Buffer, area: Rect, app: &App) {
    let th = app.th;
    let inner = boxed(buf, area, "Steps", th);
    let screens = Screen::ALL
        .into_iter()
        .filter(|s| !(app.run_mode == RunMode::FirstBoot && *s == Screen::Storage));
    for (y, s) in (inner.y..inner.bottom()).zip(screens) {
        let current = s == app.screen;
        let mark = if current {
            ">"
        } else if app.visited.contains(&s) && s < Screen::Summary && !app.problems(s).is_empty() {
            "!"
        } else if app.visited.contains(&s) {
            "*"
        } else {
            " "
        };
        let style = if current {
            th.focus()
        } else if mark == "!" {
            th.tone(Tone::Warn)
        } else if app.visited.contains(&s) {
            th.normal()
        } else {
            th.dim()
        };
        let text = format!("{mark} {}", s.title());
        buf.set_stringn(inner.x, y, &text, inner.width as usize, style);
    }
}

fn draw_form(buf: &mut Buffer, area: Rect, app: &mut App) -> Option<(u16, u16)> {
    let th = app.th;
    let screen = app.screen;
    let items = app.items(screen);
    let foc = focusables(&items);
    let view = *app.view(screen);
    let focus_pos = if foc.is_empty() {
        None
    } else {
        Some(view.focus.min(foc.len() - 1))
    };
    let focused_item = focus_pos.map(|p| foc[p]);
    let help = focused_item
        .map(|i| items[i].explanation())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| app.intro(screen).to_string());

    let wide = area.width >= 110;
    let (main, explain) = if wide {
        let w = (area.width * 36 / 100).clamp(30, 56);
        let [m, e] = Layout::horizontal([Constraint::Min(40), Constraint::Length(w)]).areas(area);
        (m, e)
    } else {
        let help_lines = wrap(&help, area.width.saturating_sub(2) as usize).len() as u16;
        let h = (help_lines + 2).min(area.height / 3).max(3);
        let [m, e] = Layout::vertical([Constraint::Min(5), Constraint::Length(h)]).areas(area);
        (m, e)
    };

    let inner = boxed(buf, main, screen.title(), th);
    let laid = layout(&items, focused_item, inner.width.saturating_sub(1), th);
    let mut v = view;
    if let Some(p) = focus_pos {
        v.focus = p;
    }
    let cursor = form::draw(
        buf,
        inner,
        &laid,
        focused_item,
        focus_pos == Some(0),
        &mut v,
        th,
    );
    *app.view(screen) = v;

    let einner = boxed(buf, explain, "About", th);
    let lines = wrap(&help, einner.width as usize);
    let h = einner.height as usize;
    for (i, l) in lines.iter().take(h).enumerate() {
        buf.set_stringn(
            einner.x,
            einner.y + i as u16,
            l,
            einner.width as usize,
            th.normal(),
        );
    }
    if lines.len() > h && h > 0 {
        let more = if th.plain { "(more: F1)" } else { "… (F1)" };
        let w = width(more) as u16;
        if einner.width > w {
            buf.set_stringn(
                einner.right() - w,
                einner.bottom() - 1,
                more,
                w as usize,
                th.dim(),
            );
        }
    }
    let in_field = focused_item.is_some_and(|i| items[i].is_field());
    if in_field { cursor } else { None }
}

fn hints(app: &App) -> String {
    if !app.ready {
        return "Ctrl-Q quit".into();
    }
    if app.busy.is_some() {
        return "Esc cancel  F2 shell".into();
    }
    if let Some(ov) = &app.overlay {
        return match ov {
            crate::install::app::Overlay::Picker(p) => {
                if p.free {
                    "Type to search  Enter choose  Tab use typed text  Esc cancel".into()
                } else {
                    "Type to search  Enter choose  Esc cancel".into()
                }
            }
            crate::install::app::Overlay::Confirm(c) => {
                if c.typed.is_some() {
                    "Type the text shown, then Enter  Esc cancel".into()
                } else {
                    "Enter/y confirm  Esc/n cancel".into()
                }
            }
            _ => "Enter/Esc close".into(),
        };
    }
    match app.screen {
        Screen::Install => {
            if app.install.running {
                "PgUp/PgDn scroll  End follow  Esc stop  F2 shell".into()
            } else if app.install.failure.is_some() {
                "Tab choose  Enter select  PgUp/PgDn scroll  F2 shell  q quit".into()
            } else {
                "F2 shell".into()
            }
        }
        s => {
            let field = matches!(app_focused(app), Some(Act::Edit(_)));
            let mut h = String::from("Tab move  Enter select  Esc back");
            if s < Screen::Summary && !field {
                h.push_str("  n next");
            }
            if s == Screen::Software && !field {
                h.push_str("  / filter  d default");
            }
            h.push_str(if field {
                "  F1 help  Ctrl-Q quit"
            } else {
                "  ? help  q quit"
            });
            h
        }
    }
}

fn hint_lines(hints: &str, w: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for h in hints.split("  ") {
        match out.last_mut() {
            Some(l) if width(l) + 2 + width(h) <= w => {
                l.push_str("  ");
                l.push_str(h);
            }
            _ => out.push(h.to_string()),
        }
    }
    out
}

fn app_focused(app: &App) -> Option<Act> {
    let items = app.items(app.screen);
    let foc = focusables(&items);
    let f = app.views.get(&app.screen).map(|v| v.focus).unwrap_or(0);
    foc.get(f.min(foc.len().saturating_sub(1)))
        .and_then(|&i| items[i].act.clone())
}
