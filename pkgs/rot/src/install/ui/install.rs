use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};

use crate::install::app::App;
use crate::install::exec::StepStatus;
use crate::install::ui::text::{width, wrap};
use crate::install::ui::theme::Tone;
use crate::install::ui::{boxed, form};

pub fn draw(buf: &mut Buffer, area: Rect, app: &mut App) {
    let th = app.th;
    let iv = &app.install;
    let failure_lines: Vec<String> = iv
        .failure
        .as_ref()
        .map(|f| {
            let mut s = if f.cancelled {
                format!("Stopped during \"{}\".", f.step.label())
            } else {
                format!("\"{}\" failed: {}", f.step.label(), f.message)
            };
            if f.formatted {
                s.push_str("\nPartitions or file systems were already written by this attempt.");
            } else {
                s.push_str("\nNothing was written to disk.");
            }
            wrap(&s, area.width.saturating_sub(4) as usize)
        })
        .unwrap_or_default();
    let fail_h = if failure_lines.is_empty() {
        0
    } else {
        (failure_lines.len() as u16 + 3).min(area.height / 3)
    };
    let steps_h = (iv.steps.len() as u16 + 4).min(area.height / 2);
    let [top, fail, logr] = Layout::vertical([
        Constraint::Length(steps_h),
        Constraint::Length(fail_h),
        Constraint::Min(4),
    ])
    .areas(area);

    let title = if iv.running {
        "Installing"
    } else if iv.failure.is_some() {
        "Installation stopped"
    } else {
        "Installation"
    };
    let inner = boxed(buf, top, title, th);
    let total = iv.steps.len().max(1);
    let done = iv
        .steps
        .iter()
        .filter(|(_, s)| matches!(s, StepStatus::Done | StepStatus::Skipped))
        .count();
    let bar_w = inner.width.saturating_sub(8) as usize;
    let filled = bar_w * done / total;
    let (full, empty) = th.bar();
    let bar = format!(
        "{}{} {:>3}%",
        full.repeat(filled),
        empty.repeat(bar_w - filled),
        done * 100 / total
    );
    buf.set_stringn(
        inner.x,
        inner.y,
        &bar,
        inner.width as usize,
        th.tone(Tone::Accent),
    );
    for (i, (step, st)) in iv.steps.iter().enumerate() {
        let y = inner.y + 2 + i as u16;
        if y >= inner.bottom() {
            break;
        }
        let (mark, tone) = match st {
            StepStatus::Pending => ("[ ]", Tone::Dim),
            StepStatus::Running => ("[>]", Tone::Accent),
            StepStatus::Done => ("[x]", Tone::Good),
            StepStatus::Skipped => ("[-]", Tone::Dim),
            StepStatus::Failed => ("[!]", Tone::Bad),
        };
        let mut text = format!("{mark} {}", step.label());
        if *st == StepStatus::Skipped {
            text.push_str(" (nothing to do)");
        }
        buf.set_stringn(inner.x, y, &text, inner.width as usize, th.tone(tone));
    }
    if iv.cancel_requested && iv.running {
        let msg = "Stopping at the next safe point...";
        let w = width(msg) as u16;
        if inner.width > w {
            buf.set_stringn(
                inner.right() - w,
                inner.y + 1,
                msg,
                w as usize,
                th.tone(Tone::Warn),
            );
        }
    }

    if fail_h > 0 {
        let finner = boxed(buf, fail, "What now?", th);
        let text_h = finner.height.saturating_sub(1) as usize;
        for (i, l) in failure_lines.iter().take(text_h).enumerate() {
            buf.set_stringn(
                finner.x,
                finner.y + i as u16,
                l,
                finner.width as usize,
                th.tone(Tone::Bad),
            );
        }
        let mut x = finner.x;
        let y = finner.bottom().saturating_sub(1);
        for (i, (label, _)) in app.failure_buttons().iter().enumerate() {
            let focused = i == app.install.button;
            let text = format!("{}< {label} >", if focused { "> " } else { "  " });
            let style = if focused { th.focus() } else { th.key() };
            if x >= finner.right() {
                break;
            }
            let (nx, _) = buf.set_stringn(x, y, &text, (finner.right() - x) as usize, style);
            x = nx + 1;
        }
    }

    let linner = boxed(
        buf,
        logr,
        &format!("Log ({})", app.log.path().display()),
        th,
    );
    let lw = linner.width.saturating_sub(1) as usize;
    let mut lines: Vec<String> = Vec::new();
    for l in &app.install.log {
        lines.extend(wrap(l, lw));
    }
    let h = linner.height as usize;
    let max_back = lines.len().saturating_sub(h);
    let back = app.install.back.min(max_back);
    let start = lines.len().saturating_sub(h + back);
    for (i, l) in lines[start..lines.len() - back].iter().enumerate() {
        let style = if l.starts_with("$ ") {
            th.bold()
        } else if l.starts_with("error:") {
            th.tone(Tone::Bad)
        } else if l.starts_with("== ") {
            th.heading()
        } else {
            th.normal()
        };
        buf.set_stringn(linner.x, linner.y + i as u16, l, lw, style);
    }
    form::scrollbar(buf, linner, start, lines.len(), h, th);
    app.install.log_height = h;
    app.install.wrapped = lines.len();
    app.install.back = back;
}
