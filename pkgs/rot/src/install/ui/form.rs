use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::install::app::Act;
use crate::install::origin::Origin;
use crate::install::ui::text::{pad, tail_fit, width, wrap};
use crate::install::ui::theme::{Theme, Tone};

#[derive(Clone, Debug)]
pub enum Kind {
    Heading(String),
    Para(String, Tone),
    Blank,
    Pair(String, String),
    Check {
        label: String,
        on: bool,
        note: String,
    },
    Radio {
        label: String,
        on: bool,
        note: String,
    },
    Field {
        label: String,
        value: String,
        /// Display column of the cursor within `value`.
        cursor: usize,
        secret: bool,
        error: Option<String>,
        hint: String,
    },
    Choice {
        label: String,
        value: String,
    },
    Button(String),
    /// One line of runs with their own foreground and background colours (previews); plain
    /// mode draws the text alone.
    Styled(Vec<Run>),
}

#[derive(Clone, Debug)]
pub struct Run {
    pub text: String,
    pub fg: Option<(u8, u8, u8)>,
    pub bg: Option<(u8, u8, u8)>,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    pub act: Option<Act>,
    pub help: String,
    /// Disabled items still take focus so their explanation can be read.
    pub enabled: bool,
    pub origin: Option<Origin>,
}

impl Item {
    fn new(kind: Kind) -> Item {
        Item {
            kind,
            act: None,
            help: String::new(),
            enabled: true,
            origin: None,
        }
    }

    pub fn heading(s: impl Into<String>) -> Item {
        Item::new(Kind::Heading(s.into()))
    }

    pub fn para(s: impl Into<String>) -> Item {
        Item::new(Kind::Para(s.into(), Tone::Normal))
    }

    pub fn tone(s: impl Into<String>, t: Tone) -> Item {
        Item::new(Kind::Para(s.into(), t))
    }

    pub fn blank() -> Item {
        Item::new(Kind::Blank)
    }

    pub fn pair(l: impl Into<String>, v: impl Into<String>) -> Item {
        Item::new(Kind::Pair(l.into(), v.into()))
    }

    pub fn check(label: impl Into<String>, on: bool, note: impl Into<String>, act: Act) -> Item {
        Item::new(Kind::Check {
            label: label.into(),
            on,
            note: note.into(),
        })
        .act(act)
    }

    pub fn radio(label: impl Into<String>, on: bool, note: impl Into<String>, act: Act) -> Item {
        Item::new(Kind::Radio {
            label: label.into(),
            on,
            note: note.into(),
        })
        .act(act)
    }

    pub fn field(
        label: impl Into<String>,
        value: impl Into<String>,
        cursor: usize,
        secret: bool,
        error: Option<String>,
        act: Act,
    ) -> Item {
        Item::new(Kind::Field {
            label: label.into(),
            value: value.into(),
            cursor,
            secret,
            error,
            hint: String::new(),
        })
        .act(act)
    }

    pub fn choice(label: impl Into<String>, value: impl Into<String>, act: Act) -> Item {
        Item::new(Kind::Choice {
            label: label.into(),
            value: value.into(),
        })
        .act(act)
    }

    pub fn button(label: impl Into<String>, act: Act) -> Item {
        Item::new(Kind::Button(label.into())).act(act)
    }

    pub fn styled(runs: Vec<Run>) -> Item {
        Item::new(Kind::Styled(runs))
    }

    pub fn act(mut self, a: Act) -> Item {
        self.act = Some(a);
        self
    }

    pub fn help(mut self, h: impl Into<String>) -> Item {
        self.help = h.into();
        self
    }

    pub fn origin(mut self, o: Origin) -> Item {
        self.origin = Some(o);
        self
    }

    pub fn explanation(&self) -> String {
        match &self.origin {
            Some(o) if self.help.is_empty() => o.line(),
            Some(o) => format!("{}\n\n{}", o.line(), self.help),
            None => self.help.clone(),
        }
    }

    pub fn enabled(mut self, e: bool) -> Item {
        self.enabled = e;
        self
    }

    pub fn hint(mut self, h: impl Into<String>) -> Item {
        if let Kind::Field { hint, .. } = &mut self.kind {
            *hint = h.into();
        }
        self
    }

    pub fn focusable(&self) -> bool {
        self.act.is_some()
    }

    pub fn is_field(&self) -> bool {
        matches!(self.kind, Kind::Field { .. })
    }
}

pub fn focusables(items: &[Item]) -> Vec<usize> {
    items
        .iter()
        .enumerate()
        .filter(|(_, i)| i.focusable())
        .map(|(n, _)| n)
        .collect()
}

pub struct Laid {
    pub lines: Vec<Line<'static>>,
    /// First line and line count of each item.
    pub spans: Vec<(usize, usize)>,
    /// (line, column) of the focused input field's cursor.
    pub cursor: Option<(usize, u16)>,
}

fn styled(s: String, st: Style) -> Span<'static> {
    Span::styled(s, st)
}

/// Wrapped `text` lines with the item's tag after the last one, or on its own line.
fn tagged(text: &str, avail: usize, tag: Option<&str>) -> (Vec<String>, Option<bool>) {
    let mut out = wrap(text, avail);
    let Some(tag) = tag else {
        return (out, None);
    };
    let last = out.last().map(|l| width(l)).unwrap_or(0);
    if last + 2 + width(tag) <= avail {
        (out, Some(true))
    } else {
        out.push(String::new());
        (out, Some(false))
    }
}

pub fn layout(items: &[Item], focus: Option<usize>, w: u16, th: Theme) -> Laid {
    let w = (w as usize).max(8);
    let body_w = w.saturating_sub(2).max(4);
    let choice_col = items
        .iter()
        .filter_map(|i| match &i.kind {
            Kind::Choice { label, .. } => Some(width(label) + 2),
            _ => None,
        })
        .max()
        .filter(|c| *c <= body_w / 2);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut spans = Vec::with_capacity(items.len());
    let mut cursor = None;
    for (idx, item) in items.iter().enumerate() {
        let start = lines.len();
        let focused = focus == Some(idx);
        let lead = if focused {
            th.pointer().to_string()
        } else {
            "  ".to_string()
        };
        let base = if item.enabled { th.normal() } else { th.dim() };
        let tag = item.origin.as_ref().map(|o| th.tag(o.tag()));
        let sel = if focused { th.focus() } else { base };
        match &item.kind {
            Kind::Heading(s) => {
                for l in wrap(s, w) {
                    lines.push(Line::from(vec![styled(l, th.heading())]));
                }
            }
            Kind::Para(s, t) => {
                for l in wrap(s, body_w) {
                    lines.push(Line::from(vec![
                        styled("  ".into(), base),
                        styled(l, th.tone(*t)),
                    ]));
                }
            }
            Kind::Blank => lines.push(Line::from("")),
            Kind::Pair(label, value) => {
                let label_col = width(label) + 2;
                if label_col > body_w / 2 {
                    for l in wrap(label, body_w) {
                        lines.push(Line::from(vec![
                            styled(lead.clone(), sel),
                            styled(l, th.bold()),
                        ]));
                    }
                    for l in wrap(value, body_w.saturating_sub(2).max(4)) {
                        lines.push(Line::from(vec![styled(format!("    {l}"), base)]));
                    }
                } else {
                    let vw = body_w - label_col;
                    for (i, l) in wrap(value, vw).into_iter().enumerate() {
                        let left = if i == 0 {
                            pad(&format!("{label}:"), label_col)
                        } else {
                            " ".repeat(label_col)
                        };
                        lines.push(Line::from(vec![
                            styled(if i == 0 { lead.clone() } else { "  ".into() }, sel),
                            styled(left, if focused { sel } else { th.dim() }),
                            styled(l, base),
                        ]));
                    }
                }
            }
            Kind::Check { label, on, note } | Kind::Radio { label, on, note } => {
                let mark = if matches!(item.kind, Kind::Check { .. }) {
                    th.check(*on)
                } else {
                    th.radio(*on)
                };
                let text_w = body_w.saturating_sub(4).max(4);
                let (label_lines, tag_at) = tagged(label, text_w, tag.as_deref());
                let n = label_lines.len();
                for (i, l) in label_lines.into_iter().enumerate() {
                    let mut spans = if i == 0 {
                        vec![
                            styled(lead.clone(), sel),
                            styled(format!("{mark} "), sel),
                            styled(l, sel),
                        ]
                    } else {
                        vec![styled(format!("      {l}"), base)]
                    };
                    if i + 1 == n
                        && let (Some(t), Some(_)) = (&tag, tag_at)
                    {
                        spans.push(styled(format!("  {t}"), th.dim()));
                    }
                    lines.push(Line::from(spans));
                }
                if !note.is_empty() {
                    for l in wrap(note, text_w) {
                        lines.push(Line::from(vec![styled(format!("      {l}"), th.dim())]));
                    }
                }
            }
            Kind::Field {
                label,
                value,
                cursor: cur,
                secret,
                error,
                hint,
            } => {
                let (label_lines, tag_at) = tagged(label, body_w, tag.as_deref());
                let n = label_lines.len();
                for (i, l) in label_lines.into_iter().enumerate() {
                    let mut spans = vec![
                        styled(if i == 0 { lead.clone() } else { "  ".into() }, sel),
                        styled(l, if focused { sel } else { th.bold() }),
                    ];
                    if i + 1 == n
                        && let (Some(t), Some(_)) = (&tag, tag_at)
                    {
                        spans.push(styled(format!("  {t}"), th.dim()));
                    }
                    lines.push(Line::from(spans));
                }
                let box_w = body_w.saturating_sub(4).max(4);
                let shown: String = if *secret {
                    std::iter::repeat_n(th.secret_char(), value.chars().count()).collect()
                } else {
                    value.clone()
                };
                let cur_col = if *secret { shown.chars().count() } else { *cur };
                let prefix: String = if *secret {
                    shown.clone()
                } else {
                    let mut acc = String::new();
                    let mut wsum = 0;
                    for g in
                        unicode_segmentation::UnicodeSegmentation::graphemes(value.as_str(), true)
                    {
                        if wsum >= cur_col {
                            break;
                        }
                        wsum += width(g);
                        acc.push_str(g);
                    }
                    acc
                };
                let (visible_prefix, _) = tail_fit(&prefix, box_w.saturating_sub(1));
                let rest: String = {
                    let skip = prefix.len().min(shown.len());
                    let tail = if *secret { "" } else { &shown[skip..] };
                    let room = box_w.saturating_sub(width(&visible_prefix));
                    let mut acc = String::new();
                    let mut wsum = 0;
                    for g in unicode_segmentation::UnicodeSegmentation::graphemes(tail, true) {
                        if wsum + width(g) > room {
                            break;
                        }
                        wsum += width(g);
                        acc.push_str(g);
                    }
                    acc
                };
                let field_text = pad(&format!("{visible_prefix}{rest}"), box_w);
                let field_style = if focused { th.focus() } else { th.normal() };
                let line_no = lines.len();
                lines.push(Line::from(vec![
                    styled("    ".into(), base),
                    styled("[".into(), th.dim()),
                    styled(field_text, field_style),
                    styled("]".into(), th.dim()),
                ]));
                if focused {
                    let col = 5 + width(&visible_prefix);
                    cursor = Some((line_no, col.min(u16::MAX as usize) as u16));
                }
                if let Some(e) = error {
                    for l in wrap(e, body_w.saturating_sub(2)) {
                        lines.push(Line::from(vec![styled(
                            format!("    {l}"),
                            th.tone(Tone::Bad),
                        )]));
                    }
                } else if !hint.is_empty() {
                    for l in wrap(hint, body_w.saturating_sub(2)) {
                        lines.push(Line::from(vec![styled(format!("    {l}"), th.dim())]));
                    }
                }
            }
            Kind::Choice { label, value } => {
                let (first, indent, text) = match choice_col {
                    Some(col) => (
                        pad(&format!("{label}:"), col),
                        " ".repeat(col),
                        value.clone(),
                    ),
                    None => (String::new(), "  ".to_string(), format!("{label}: {value}")),
                };
                let avail = body_w.saturating_sub(width(&first)).max(4);
                let (value_lines, tag_at) = tagged(&text, avail, tag.as_deref());
                let n = value_lines.len();
                for (i, l) in value_lines.into_iter().enumerate() {
                    let mut spans = if i == 0 {
                        vec![
                            styled(lead.clone(), sel),
                            styled(first.clone(), if focused { sel } else { th.dim() }),
                            styled(l, sel),
                        ]
                    } else {
                        vec![styled(format!("  {indent}{l}"), base)]
                    };
                    if i + 1 == n
                        && let Some(t) = &tag
                    {
                        let gap = if tag_at == Some(true) { "  " } else { "" };
                        spans.push(styled(format!("{gap}{t}"), th.dim()));
                    }
                    lines.push(Line::from(spans));
                }
            }
            Kind::Styled(runs) => {
                let mut v = vec![styled("  ".into(), base)];
                for r in runs {
                    let mut st = base;
                    if !th.plain {
                        if let Some((r, g, b)) = r.fg {
                            st = st.fg(Color::Rgb(r, g, b));
                        }
                        if let Some((r, g, b)) = r.bg {
                            st = st.bg(Color::Rgb(r, g, b));
                        }
                    }
                    v.push(styled(r.text.clone(), st));
                }
                lines.push(Line::from(v));
            }
            Kind::Button(label) => {
                let text = format!("< {label} >");
                for (i, l) in wrap(&text, body_w).into_iter().enumerate() {
                    let st = if focused {
                        sel
                    } else if item.enabled {
                        th.key()
                    } else {
                        th.dim()
                    };
                    lines.push(Line::from(vec![
                        styled(if i == 0 { lead.clone() } else { "  ".into() }, sel),
                        styled(l, st),
                    ]));
                }
            }
        }
        spans.push((start, lines.len() - start));
    }
    Laid {
        lines,
        spans,
        cursor,
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct View {
    /// Index into the focusable items.
    pub focus: usize,
    pub scroll: usize,
    /// Keep the focused item visible; cleared by page scrolling.
    pub follow: bool,
    pub total: usize,
    pub height: usize,
}

pub fn draw(
    buf: &mut Buffer,
    area: Rect,
    laid: &Laid,
    focused_item: Option<usize>,
    first_focusable: bool,
    view: &mut View,
    th: Theme,
) -> Option<(u16, u16)> {
    if area.is_empty() {
        return None;
    }
    let h = area.height as usize;
    let total = laid.lines.len();
    let needs_bar = total > h;
    let text_w = if needs_bar {
        area.width.saturating_sub(1)
    } else {
        area.width
    };
    if view.follow
        && let Some(fi) = focused_item
    {
        let (start, len) = laid.spans[fi];
        if first_focusable && start + len <= h {
            view.scroll = 0;
        }
        if start < view.scroll {
            view.scroll = start;
        } else if start + len > view.scroll + h {
            view.scroll = (start + len).saturating_sub(h).min(start);
        }
    }
    view.scroll = view.scroll.min(total.saturating_sub(h));
    view.total = total;
    view.height = h;
    for (row, line) in laid.lines.iter().skip(view.scroll).take(h).enumerate() {
        buf.set_line(area.x, area.y + row as u16, line, text_w);
    }
    if needs_bar {
        scrollbar(buf, area, view.scroll, total, h, th);
    }
    laid.cursor.and_then(|(line, col)| {
        (line >= view.scroll && line < view.scroll + h && col < text_w)
            .then(|| (area.x + col, area.y + (line - view.scroll) as u16))
    })
}

pub fn scrollbar(buf: &mut Buffer, area: Rect, scroll: usize, total: usize, h: usize, th: Theme) {
    if h < 3 || total <= h {
        return;
    }
    let x = area.right() - 1;
    let (up, down) = th.arrows();
    let (track, thumb) = th.track();
    let inner = h - 2;
    let thumb_len = ((inner * h) / total).clamp(1, inner);
    let max_scroll = total - h;
    let thumb_pos = (scroll * (inner - thumb_len))
        .checked_div(max_scroll)
        .unwrap_or(0);
    buf.set_string(x, area.y, up, th.dim());
    buf.set_string(x, area.y + h as u16 - 1, down, th.dim());
    for i in 0..inner {
        let s = if i >= thumb_pos && i < thumb_pos + thumb_len {
            thumb
        } else {
            track
        };
        buf.set_string(x, area.y + 1 + i as u16, s, th.dim());
    }
}
