//! Shared widgets: a searchable picker, text and secret fields, styles.
//! Monochrome: the selection is inverted; the pink accent marks focus only.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};
use rot_sys::secret::Secret;

/// Rot's accent (muted cherry blossom) in the 256-colour palette.
const ACCENT: Color = Color::Indexed(175);

/// The style of the focused frame: the accent under a graphical terminal,
/// bold on the Linux console (whose palette is a grey ramp, no indexed colour).
pub fn focus() -> Style {
    if std::env::var("TERM").is_ok_and(|t| t == "linux") {
        Style::new().add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(ACCENT)
    }
}

pub fn selected() -> Style {
    Style::new().add_modifier(Modifier::REVERSED)
}

pub fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

pub fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

pub fn block(title: &str, focused: bool) -> Block<'static> {
    let b = Block::bordered().title(format!(" {title} "));
    if focused {
        b.border_style(focus())
    } else {
        b
    }
}

/// Wrapped plain text.
pub fn text(f: &mut Frame, area: Rect, lines: Vec<Line<'static>>) {
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

/// A list of rows with a cursor. `disabled` rows are shown dim and skipped.
pub struct Menu {
    pub cursor: usize,
}

impl Menu {
    pub fn new() -> Menu {
        Menu { cursor: 0 }
    }

    /// Move by `delta` over rows where `ok(i)` holds.
    pub fn step(&mut self, len: usize, delta: i32, ok: impl Fn(usize) -> bool) {
        let mut c = self.cursor as i64;
        for _ in 0..len {
            c += i64::from(delta);
            if c < 0 || c >= len as i64 {
                return;
            }
            if ok(c as usize) {
                self.cursor = c as usize;
                return;
            }
        }
    }

    /// Up/Down/PageUp/PageDown/Home/End; true if handled.
    pub fn key(&mut self, k: &KeyEvent, len: usize, ok: impl Fn(usize) -> bool + Copy) -> bool {
        match k.code {
            KeyCode::Up => self.step(len, -1, ok),
            KeyCode::Down => self.step(len, 1, ok),
            KeyCode::PageUp => (0..10).for_each(|_| self.step(len, -1, ok)),
            KeyCode::PageDown => (0..10).for_each(|_| self.step(len, 1, ok)),
            KeyCode::Home => {
                self.cursor = len;
                (0..len).for_each(|_| self.step(len, -1, ok));
            }
            KeyCode::End => (0..len).for_each(|_| self.step(len, 1, ok)),
            _ => return false,
        }
        true
    }

    /// First selectable row at or after the cursor.
    pub fn settle(&mut self, len: usize, ok: impl Fn(usize) -> bool) {
        if len == 0 {
            self.cursor = 0;
            return;
        }
        self.cursor = self.cursor.min(len - 1);
        if !ok(self.cursor) {
            self.cursor = (self.cursor..len)
                .chain(0..self.cursor)
                .find(|&i| ok(i))
                .unwrap_or(0);
        }
    }

    pub fn render(
        &self,
        f: &mut Frame,
        area: Rect,
        title: &str,
        focused: bool,
        rows: Vec<Line<'static>>,
    ) {
        let mut st = ListState::default().with_selected(Some(self.cursor));
        let items: Vec<ListItem> = rows.into_iter().map(ListItem::new).collect();
        let list = List::new(items)
            .block(block(title, focused))
            .highlight_style(if focused { selected() } else { bold() });
        f.render_stateful_widget(list, area, &mut st);
    }
}

/// A list filtered by typing.
pub struct Picker {
    pub items: Vec<String>,
    pub filter: String,
    menu: Menu,
}

impl Picker {
    pub fn new(items: impl IntoIterator<Item = String>, initial: &str) -> Picker {
        let mut p = Picker {
            items: items.into_iter().collect(),
            filter: String::new(),
            menu: Menu::new(),
        };
        p.menu.cursor = p.items.iter().position(|i| i == initial).unwrap_or(0);
        p
    }

    fn visible(&self) -> Vec<usize> {
        let f = self.filter.to_lowercase();
        (0..self.items.len())
            .filter(|&i| f.is_empty() || self.items[i].to_lowercase().contains(&f))
            .collect()
    }

    pub fn selected(&self) -> Option<&str> {
        let v = self.visible();
        v.get(self.menu.cursor.min(v.len().saturating_sub(1)))
            .map(|&i| self.items[i].as_str())
    }

    pub fn key(&mut self, k: &KeyEvent) -> bool {
        let n = self.visible().len();
        if self.menu.key(k, n, |_| true) {
            return true;
        }
        match k.code {
            KeyCode::Char(c) if !c.is_control() => {
                let keep = self.selected().map(str::to_string);
                self.filter.push(c);
                self.reselect(keep);
            }
            KeyCode::Backspace => {
                let keep = self.selected().map(str::to_string);
                self.filter.pop();
                self.reselect(keep);
            }
            _ => return false,
        }
        true
    }

    fn reselect(&mut self, keep: Option<String>) {
        let v = self.visible();
        self.menu.cursor = keep
            .and_then(|k| v.iter().position(|&i| self.items[i] == k))
            .unwrap_or(0);
    }

    pub fn render(&self, f: &mut Frame, area: Rect, title: &str, focused: bool) {
        let v = self.visible();
        let rows = v
            .iter()
            .map(|&i| Line::from(self.items[i].clone()))
            .collect();
        let t = if self.filter.is_empty() {
            format!("{title} — type to search")
        } else {
            format!("{title} — “{}”", self.filter)
        };
        let mut m = Menu::new();
        m.cursor = self.menu.cursor.min(v.len().saturating_sub(1));
        m.render(f, area, &t, focused, rows);
    }
}

/// A one-line text field.
pub struct Field {
    pub label: &'static str,
    pub value: String,
}

impl Field {
    pub fn new(label: &'static str, value: &str) -> Field {
        Field {
            label,
            value: value.into(),
        }
    }

    pub fn key(&mut self, k: &KeyEvent) -> bool {
        match k.code {
            KeyCode::Char(c) if !c.is_control() => self.value.push(c),
            KeyCode::Backspace => {
                self.value.pop();
            }
            _ => return false,
        }
        true
    }
}

/// A masked field; the value lives in a [`Secret`].
pub struct SecretField {
    pub label: &'static str,
    pub value: Secret,
}

impl SecretField {
    pub fn new(label: &'static str) -> SecretField {
        SecretField {
            label,
            value: Secret::default(),
        }
    }

    pub fn key(&mut self, k: &KeyEvent) -> bool {
        match k.code {
            KeyCode::Char(c) if !c.is_control() => self.value.push(c),
            KeyCode::Backspace => {
                self.value.pop();
            }
            _ => return false,
        }
        true
    }
}

/// `label: value` with the value inverted when focused.
pub fn field_line(label: &str, value: String, focused: bool) -> Line<'static> {
    let v = if focused {
        Span::styled(format!(" {value}▏"), selected())
    } else {
        Span::raw(format!(" {value}"))
    };
    let l = if focused {
        Span::styled(format!("{label:>22}:"), bold())
    } else {
        Span::raw(format!("{label:>22}:"))
    };
    Line::from(vec![l, v])
}

pub fn checkbox(on: bool) -> &'static str {
    if on { "[x]" } else { "[ ]" }
}
