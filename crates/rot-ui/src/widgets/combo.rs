use crate::widget::{Avail, Constraint, MeasureCx, Measured};
use std::time::{Duration, Instant};

use crate::layout::{Align, Layout, Space};
use crate::popup::{KeyAction, PopupContent, PopupResult, PopupSpec};
use crate::ui::Ui;
use crate::widget::{
    Access, BUTTON_LEFT, Cx, Event, Id, Input, Key, KeyPress, PaintCx, Role, Widget,
};

use super::{List, ListRow, TextInput, control_frame};

pub const SEARCH_THRESHOLD: usize = 8;

const POPUP_ROWS: usize = 8;

pub(super) struct ComboList {
    items: Vec<String>,
    selected: Option<usize>,
    list: Option<Id<List>>,
    search: Option<Id<TextInput>>,

    shown: Vec<usize>,
    preview: bool,
}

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
    pub(super) fn boxed(items: Vec<String>, selected: Option<usize>) -> Box<ComboList> {
        Box::new(ComboList {
            items,
            selected,
            list: None,
            search: None,
            shown: Vec::new(),
            preview: false,
        })
    }

    pub(super) fn families(items: Vec<String>, selected: Option<usize>) -> Box<ComboList> {
        Box::new(ComboList {
            items,
            selected,
            list: None,
            search: None,
            shown: Vec::new(),
            preview: true,
        })
    }

    fn rows(&self) -> Vec<ListRow> {
        self.shown
            .iter()
            .filter_map(|i| self.items.get(*i))
            .map(|t| {
                let row = ListRow::new(t.clone());
                if self.preview {
                    row.family(t.clone())
                } else {
                    row
                }
            })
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
        ui.set_layout(
            root,
            Layout::column()
                .pad(Space::Xs)
                .gap(Space::Xs)
                .align(Align::Stretch),
        );
        let look = ui.theme().panel();
        ui.set_look(root, look);
        self.shown = (0..self.items.len()).collect();
        if self.preview || self.items.len() > SEARCH_THRESHOLD {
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

#[derive(Default)]
pub(super) struct Dropdown {
    open: bool,
    dismissed: Option<Instant>,
    arrow: super::Glyph,
}

pub(super) enum Step {
    Open,
    Choose(usize),
    Used,
    Ignored,
}

pub(super) fn step_index(key: Key, current: Option<usize>, n: usize) -> Option<usize> {
    let last = n.checked_sub(1)?;
    Some(match key {
        Key::Up => current.map_or(0, |c| c.saturating_sub(1)),
        Key::Down => current.map_or(0, |c| (c + 1).min(last)),
        Key::Home => 0,
        Key::End => last,
        _ => return None,
    })
}

impl Dropdown {
    pub(super) fn opened(&mut self) {
        self.open = true;
    }

    pub(super) fn measured(cx: &mut MeasureCx<'_>, content_w: impl FnOnce(f32) -> f32) -> Measured {
        let look = cx.look(&cx.theme.button);
        let h = cx.theme.metrics.control_h;
        let b = super::control_baseline(cx, &look, h);
        Measured::from((content_w(look.pad_x), h)).with_baseline(b)
    }

    pub(super) fn handle(&mut self, cx: &mut Cx<'_>, ev: &Input) -> Step {
        match ev {
            Input::PointerEnter | Input::PointerLeave | Input::FocusIn | Input::FocusOut => {
                cx.repaint();
                Step::Ignored
            }
            Input::Press {
                button: BUTTON_LEFT,
                ..
            } => {
                let again = self.dismissed.is_some_and(|t| t.elapsed() < REOPEN_GUARD);
                if !self.open && !again {
                    Step::Open
                } else {
                    Step::Used
                }
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => Step::Used,
            Input::Popup(r) => {
                self.open = false;
                match r {
                    PopupResult::Index(i) => Step::Choose(*i),
                    _ => {
                        self.dismissed = Some(Instant::now());
                        cx.repaint();
                        Step::Used
                    }
                }
            }
            Input::Key(k) if !k.mods.ctrl && !k.mods.shift => {
                let open_key = matches!(k.key, Key::Enter | Key::Space | Key::F(4))
                    || (k.key == Key::Down && k.mods.alt);
                if open_key { Step::Open } else { Step::Ignored }
            }
            _ => Step::Ignored,
        }
    }

    pub(super) fn paint(&mut self, cx: &mut PaintCx<'_, '_>, text: &str, family: Option<&str>) {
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
        let base = cx.theme.text_style(&look);
        let style = match family {
            Some(f) => {
                let mut st = base.clone();
                st.families.insert(0, f.to_string());
                std::borrow::Cow::Owned(st)
            }
            None => std::borrow::Cow::Borrowed(base),
        };
        let l = cx.text.layout_cached(text, &style, None, s);
        let arrow_w = crate::geom::px(cx.theme.metrics.control_h * 0.5, s);
        let (tx, ty) = super::text_origin(cx.bounds, inner, crate::geom::px(look.pad_x, s), &l, s);
        let clip = cx.painter.clip();
        let mut text_clip = clip.intersect(&inner);
        text_clip.x1 = text_clip.x1.min(inner.x1 - arrow_w);
        cx.painter.set_clip(text_clip);
        cx.painter.text(cx.text, &l, tx, ty, look.fg);
        cx.painter.set_clip(clip);

        let ah = arrow_w / 2;
        let area = crate::geom::PxRect::new(
            inner.x1 - arrow_w - ah / 2,
            inner.y0 + (inner.h() - ah) / 2,
            inner.x1 - ah / 2,
            inner.y0 + (inner.h() - ah) / 2 + ah,
        );
        self.arrow.draw(cx.painter, area, look.fg, None, |w, h| {
            let mut pb = tiny_skia::PathBuilder::new();
            pb.move_to(0.0, 0.0);
            pb.line_to(w, 0.0);
            pb.line_to(w / 2.0, h);
            pb.close();
            pb.finish()
        });
    }
}

pub struct ComboBox {
    items: Vec<String>,
    selected: Option<usize>,
    dropdown: Dropdown,
    widest: Option<(rot_text::TextStyle, f32, f32)>,
}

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
            dropdown: Dropdown::default(),
            widest: None,
        }
    }
    pub fn value(&self) -> Option<usize> {
        self.selected
    }
    pub fn value_text(&self) -> Option<&str> {
        self.selected
            .and_then(|i| self.items.get(i))
            .map(String::as_str)
    }

    pub fn set_value(&mut self, i: Option<usize>) -> bool {
        let i = i.filter(|i| *i < self.items.len());
        if i == self.selected {
            return false;
        }
        self.selected = i;
        true
    }

    pub fn set_items<S: Into<String>>(&mut self, items: impl IntoIterator<Item = S>) -> bool {
        let items: Vec<String> = items.into_iter().map(Into::into).collect();
        if items == self.items {
            return false;
        }
        self.items = items;
        self.widest = None;
        self.selected = self.selected.filter(|i| *i < self.items.len());
        true
    }

    fn choose(&mut self, cx: &mut Cx<'_>, i: usize) {
        if self.selected != Some(i) && i < self.items.len() {
            self.selected = Some(i);
            cx.emit(Event::SelectionChanged(cx.id, i));
        }
        cx.repaint();
    }

    fn open(&mut self, cx: &mut Cx<'_>) {
        if self.items.is_empty() {
            return;
        }
        self.dropdown.opened();
        let content = ComboList::boxed(self.items.clone(), self.selected);
        let mut spec = PopupSpec::below(cx.bounds, content);
        spec.min_width = cx.bounds.w();
        cx.open_popup(spec);
        cx.repaint();
    }
}

impl Widget for ComboBox {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.button);
        let st = cx.theme.text_style(&look);
        let widest = match c.width {
            Avail::MinContent => 0.0,
            _ => match &self.widest {
                Some((cached, scale, w)) if cached == st && *scale == cx.scale => *w,
                _ => {
                    let w = self
                        .items
                        .iter()
                        .map(|i| cx.text.layout(i, st, None, cx.scale).width().ceil())
                        .fold(0.0, f32::max);
                    self.widest = Some((st.clone(), cx.scale, w));
                    w
                }
            },
        };
        let h = cx.theme.metrics.control_h;
        Dropdown::measured(cx, |pad| (widest + 2.0 * pad + h).max(h * 4.0))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let text = self
            .selected
            .and_then(|i| self.items.get(i))
            .map_or("", String::as_str);
        self.dropdown.paint(cx, text, None);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match self.dropdown.handle(cx, ev) {
            Step::Open => {
                self.open(cx);
                true
            }
            Step::Choose(i) => {
                self.choose(cx, i);
                true
            }
            Step::Used => true,
            Step::Ignored => match ev {
                Input::Key(k) if !k.mods.ctrl && !k.mods.alt => {
                    match step_index(k.key, self.selected, self.items.len()) {
                        Some(t) => {
                            self.choose(cx, t);
                            true
                        }
                        None => false,
                    }
                }
                _ => false,
            },
        }
    }

    fn focusable(&self) -> bool {
        true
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
