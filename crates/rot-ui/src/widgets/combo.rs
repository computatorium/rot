use crate::widget::{Constraint, MeasureCx, Measured};
use std::time::{Duration, Instant};

use rot_text::TextLayout;

use crate::layout::Layout;
use crate::popup::{KeyAction, PopupContent, PopupResult, PopupSpec};
use crate::ui::Ui;
use crate::widget::{
    Access, BUTTON_LEFT, Cx, Event, Id, Input, Key, KeyPress, PaintCx, Role, Widget,
};

use super::{List, ListRow, TextInput, control_frame};

/// Lists longer than this get a search field.
pub const SEARCH_THRESHOLD: usize = 8;

/// Rows shown at once in the popup list.
const POPUP_ROWS: usize = 8;

/// The popup of a [`ComboBox`]: the list, with a search field above it when
/// there are more than [`SEARCH_THRESHOLD`] entries.
struct ComboList {
    items: Vec<String>,
    selected: Option<usize>,
    list: Option<Id<List>>,
    search: Option<Id<TextInput>>,
    /// Index into `items` of every row currently shown.
    shown: Vec<usize>,
}

/// Indices of the items containing `needle` (case-insensitive); all when
/// the needle is empty.
pub fn filter_items(items: &[String], needle: &str) -> Vec<usize> {
    let n = needle.trim().to_lowercase();
    items
        .iter()
        .enumerate()
        .filter(|(_, i)| n.is_empty() || i.to_lowercase().contains(&n))
        .map(|(i, _)| i)
        .collect()
}

impl ComboList {
    fn rows(&self) -> Vec<ListRow> {
        self.shown
            .iter()
            .map(|i| ListRow::new(self.items[*i].clone()))
            .collect()
    }

    fn current(&self, ui: &Ui) -> Option<usize> {
        let l = ui.get(self.list?)?;
        l.value().and_then(|r| self.shown.get(r).copied())
    }
}

impl PopupContent for ComboList {
    fn build(&mut self, ui: &mut Ui) {
        let root = ui.root();
        self.shown = (0..self.items.len()).collect();
        if self.items.len() > SEARCH_THRESHOLD {
            let s = ui.add(
                root,
                TextInput::new().placeholder("Search"),
                Layout::default(),
            );
            self.search = Some(s);
        }
        let list = ui.add(
            root,
            List::new(self.rows())
                .visible_rows(self.items.len().clamp(1, POPUP_ROWS))
                .activate_on_click(true)
                .focusable(self.search.is_none()),
            Layout::default().grow(1.0),
        );
        if let Some(l) = ui.get_mut(list) {
            l.set_value(self.selected);
        }
        self.list = Some(list);
        ui.set_focus(Some(self.search.map_or(list.id(), |s| s.id())));
    }

    fn event(&mut self, ui: &mut Ui, e: Event) -> Option<PopupResult> {
        match e {
            Event::Activated(w, row) if self.list.is_some_and(|l| w == l) => {
                self.shown.get(row).map(|i| PopupResult::Index(*i))
            }
            Event::Changed(w) if self.search.is_some_and(|s| w == s) => {
                let needle = ui.get(self.search?)?.value().to_string();
                self.shown = filter_items(&self.items, &needle);
                let rows = self.rows();
                if let Some(l) = ui.get_mut(self.list?) {
                    l.set_rows(rows);
                }
                None
            }
            _ => None,
        }
    }

    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> KeyAction {
        if k.mods.ctrl || k.mods.alt {
            return KeyAction::Pass;
        }
        let Some(list) = self.list else {
            return KeyAction::Pass;
        };
        // From the search field the list is driven by these keys; with no
        // search field the list has the focus and handles them itself.
        if self.search.is_none() {
            return KeyAction::Pass;
        }
        let Some(l) = ui.get_mut(list) else {
            return KeyAction::Pass;
        };
        match k.key {
            Key::Down => l.move_selection(1),
            Key::Up => l.move_selection(-1),
            Key::PageDown => l.move_selection(POPUP_ROWS as isize - 1),
            Key::PageUp => l.move_selection(1 - POPUP_ROWS as isize),
            Key::Enter => {
                return match self.current(ui) {
                    Some(i) => KeyAction::Close(PopupResult::Index(i)),
                    None => KeyAction::Used,
                };
            }
            _ => return KeyAction::Pass,
        }
        KeyAction::Used
    }
}

/// Drop-down list. Closed it shows the chosen entry; click, Enter, Space,
/// Alt+Down or F4 open the popup, Up/Down/Home/End change the choice
/// without opening it. With more than [`SEARCH_THRESHOLD`] entries the
/// popup has a search field. Emits [`Event::SelectionChanged`].
pub struct ComboBox {
    items: Vec<String>,
    selected: Option<usize>,
    open: bool,
    dismissed: Option<Instant>,
    cache: Option<(String, f32, TextLayout)>,
}

/// A click right after the popup went away is the click that dismissed it.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

impl ComboBox {
    pub fn new<S: Into<String>>(
        items: impl IntoIterator<Item = S>,
        selected: Option<usize>,
    ) -> Self {
        let items: Vec<String> = items.into_iter().map(Into::into).collect();
        let selected = selected.filter(|i| *i < items.len());
        ComboBox {
            items,
            selected,
            open: false,
            dismissed: None,
            cache: None,
        }
    }
    pub fn value(&self) -> Option<usize> {
        self.selected
    }
    pub fn value_text(&self) -> Option<&str> {
        self.selected.map(|i| self.items[i].as_str())
    }
    /// True if it changed.
    pub fn set_value(&mut self, i: Option<usize>) -> bool {
        let i = i.filter(|i| *i < self.items.len());
        if i == self.selected {
            return false;
        }
        self.selected = i;
        self.cache = None;
        true
    }
    /// Replace the entries (the selection is kept if still in range); true
    /// if anything changed.
    pub fn set_items<S: Into<String>>(&mut self, items: impl IntoIterator<Item = S>) -> bool {
        let items: Vec<String> = items.into_iter().map(Into::into).collect();
        if items == self.items {
            return false;
        }
        self.items = items;
        self.selected = self.selected.filter(|i| *i < self.items.len());
        self.cache = None;
        true
    }

    fn choose(&mut self, cx: &mut Cx<'_>, i: usize) {
        if self.selected != Some(i) && i < self.items.len() {
            self.selected = Some(i);
            self.cache = None;
            cx.emit(Event::SelectionChanged(cx.id, i));
        }
        cx.repaint();
    }

    fn open(&mut self, cx: &mut Cx<'_>) {
        if self.items.is_empty() {
            return;
        }
        self.open = true;
        let content = ComboList {
            items: self.items.clone(),
            selected: self.selected,
            list: None,
            search: None,
            shown: Vec::new(),
        };
        let mut spec = PopupSpec::below(cx.bounds, Box::new(content));
        spec.min_width = cx.bounds.w();
        cx.open_popup(spec);
        cx.repaint();
    }
}

impl Widget for ComboBox {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.button);
        let st = cx.theme.text_style(&look);
        let widest = self
            .items
            .iter()
            .map(|i| cx.text.layout(i, st, None, cx.scale).width().ceil())
            .fold(0.0, f32::max);
        let h = cx.theme.metrics.control_h;
        let b = super::control_baseline(cx, &look, h);
        Measured::from(((widest + 2.0 * look.pad_x + h).max(h * 4.0), h)).with_baseline(b)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.button);
        let s = cx.scale;
        let bg = if self.open {
            look.bg_pressed
        } else if cx.hovered {
            look.bg_hover
        } else {
            look.bg
        };
        if let Some(bg) = bg {
            cx.painter.fill(cx.px, bg);
        }
        let inner = control_frame(cx, &look, cx.px, self.open);
        let text = self.value_text().unwrap_or("").to_string();
        let st = cx.theme.text_style(&look);
        let l = super::keyed_layout(&mut self.cache, &text, s, || {
            cx.text.layout(&text, st, None, s)
        });
        let arrow_w = crate::geom::px(cx.theme.metrics.control_h * 0.5, s);
        let (tx, ty) =
            super::baseline_origin(cx.bounds, inner, crate::geom::px(look.pad_x, s), l, s);
        let clip = cx.painter.clip();
        let mut text_clip = clip.intersect(&inner);
        text_clip.x1 = text_clip.x1.min(inner.x1 - arrow_w);
        cx.painter.set_clip(text_clip);
        cx.painter.text(cx.text, l, tx, ty, look.fg);
        cx.painter.set_clip(clip);
        // The arrow.
        let ah = arrow_w / 2;
        let area = crate::geom::PxRect::new(
            inner.x1 - arrow_w - ah / 2,
            inner.y0 + (inner.h() - ah) / 2,
            inner.x1 - ah / 2,
            inner.y0 + (inner.h() - ah) / 2 + ah,
        );
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(0.0, 0.0);
        pb.line_to(area.w() as f32, 0.0);
        pb.line_to(area.w() as f32 / 2.0, area.h() as f32);
        pb.close();
        if let Some(p) = pb.finish() {
            cx.painter.path(area, &p, look.fg, None);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerEnter | Input::PointerLeave => {
                cx.repaint();
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                ..
            } => {
                let again = self.dismissed.is_some_and(|t| t.elapsed() < REOPEN_GUARD);
                if !self.open && !again {
                    self.open(cx);
                }
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => true,
            Input::Popup(r) => {
                self.open = false;
                match r {
                    PopupResult::Index(i) => self.choose(cx, *i),
                    _ => {
                        self.dismissed = Some(Instant::now());
                        cx.repaint();
                    }
                }
                true
            }
            Input::Key(k) if !k.mods.ctrl => {
                let n = self.items.len();
                let open_key = matches!(k.key, Key::Enter | Key::Space | Key::F(4))
                    || (k.key == Key::Down && k.mods.alt);
                if open_key && !k.mods.shift {
                    self.open(cx);
                    return true;
                }
                if k.mods.alt || n == 0 {
                    return false;
                }
                let cur = self.selected;
                let t = match k.key {
                    Key::Up => cur.map_or(0, |c| c.saturating_sub(1)),
                    Key::Down => cur.map_or(0, |c| (c + 1).min(n - 1)),
                    Key::Home => 0,
                    Key::End => n - 1,
                    _ => return false,
                };
                self.choose(cx, t);
                true
            }
            Input::FocusIn | Input::FocusOut => {
                cx.repaint();
                false
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn invalidate(&mut self) {
        self.cache = None;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::ComboBox,
            value: self.value_text().map(str::to_string),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Index(self.selected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtering_is_case_insensitive_and_keeps_original_indices() {
        let items: Vec<String> = ["Dark", "Light", "Solarized Dark", "Nord"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        assert_eq!(filter_items(&items, ""), vec![0, 1, 2, 3]);
        assert_eq!(filter_items(&items, "dark"), vec![0, 2]);
        assert_eq!(filter_items(&items, "  NO "), vec![3]);
        assert!(filter_items(&items, "zzz").is_empty());
    }
}
