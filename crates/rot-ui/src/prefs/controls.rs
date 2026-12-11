use std::cell::RefCell;
use std::ops::Range;

use rot_core::schema::{Applies, Key};

use crate::Span;
use crate::layout::{Align, Layout, Space};
use crate::theme::Tone;
use crate::ui::Ui;
use crate::widget::{Container, Event, Id, WidgetId};
use crate::widgets::{Button, ButtonStyle, Checkbox, ComboBox, Label, Slider, SpinBox, TextInput};

const CUSTOM: &str = "Custom\u{2026}";
const DOT: &str = "\u{25cf}";
const RESET_ICON: &str = "edit-undo-symbolic;edit-undo";
const REMOVE_ICON: &str = "list-remove-symbolic;edit-delete-symbolic";
const SLIDER_PAGES: f64 = 10.0;
const SAME: f64 = 1e-9;

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub value: f64,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumberSpec {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub decimals: usize,
    pub unit: String,
    pub slider: bool,
    pub presets: Vec<Preset>,
}

impl NumberSpec {
    pub fn of(key: &Key) -> Option<NumberSpec> {
        let (min, max) = key.ty.bounds()?;
        let mut presets: Vec<Preset> = key
            .presets
            .iter()
            .map(|v| Preset {
                value: *v,
                label: key.preset_label(*v),
            })
            .collect();
        presets.extend(key.never.map(|v| Preset {
            value: v,
            label: key.preset_label(v),
        }));
        Some(NumberSpec {
            min,
            max,
            step: key.step_size(),
            decimals: key.decimals(),
            unit: if key.unit.is_empty() {
                String::new()
            } else {
                format!(" {}", key.unit)
            },
            slider: key.slider && presets.is_empty(),
            presets,
        })
    }

    pub fn level(
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
        unit: &str,
        slider: bool,
    ) -> NumberSpec {
        NumberSpec {
            min,
            max,
            step,
            decimals,
            unit: unit.to_string(),
            slider,
            presets: Vec::new(),
        }
    }

    pub fn is_whole(&self) -> bool {
        self.decimals == 0
    }

    fn spin(&self, value: f64) -> SpinBox {
        SpinBox::new(self.min, self.max, value)
            .step(self.step)
            .decimals(self.decimals)
            .suffix(self.unit.clone())
    }

    fn preset_at(&self, value: f64) -> Option<usize> {
        self.presets
            .iter()
            .position(|p| (p.value - value).abs() < SAME)
    }
}

pub enum NumberCtl {
    Spin(Id<SpinBox>),
    Slider(Id<Slider>),
    Presets {
        combo: Id<ComboBox>,
        spin: Id<SpinBox>,
        spec: NumberSpec,
    },
}

impl NumberCtl {
    pub fn add(
        ui: &mut Ui,
        parent: impl Into<WidgetId>,
        spec: &NumberSpec,
        value: f64,
    ) -> NumberCtl {
        let parent = parent.into();
        let grow = Layout::default().grow(1.0);
        if spec.slider {
            let page = ((spec.max - spec.min) / SLIDER_PAGES).max(spec.step);
            let slider = Slider::new(spec.min, spec.max, value)
                .step(spec.step)
                .page(page)
                .decimals(spec.decimals)
                .unit(spec.unit.clone());
            return NumberCtl::Slider(ui.add(parent, slider, grow));
        }
        if spec.presets.is_empty() {
            return NumberCtl::Spin(ui.add(parent, spec.spin(value), grow));
        }
        let at = spec.preset_at(value).unwrap_or(spec.presets.len());
        let labels = spec
            .presets
            .iter()
            .map(|p| p.label.clone())
            .chain([CUSTOM.to_string()]);
        let combo = ui.add(parent, ComboBox::new(labels, Some(at)), Layout::default());
        let spin = ui.add(parent, spec.spin(value), grow);
        ui.set_hidden(spin, at < spec.presets.len());
        NumberCtl::Presets {
            combo,
            spin,
            spec: spec.clone(),
        }
    }

    pub fn main(&self) -> WidgetId {
        match self {
            NumberCtl::Spin(s) => s.id(),
            NumberCtl::Slider(s) => s.id(),
            NumberCtl::Presets { combo, .. } => combo.id(),
        }
    }

    pub fn owns(&self, id: WidgetId) -> bool {
        match self {
            NumberCtl::Spin(s) => s.id() == id,
            NumberCtl::Slider(s) => s.id() == id,
            NumberCtl::Presets { combo, spin, .. } => combo.id() == id || spin.id() == id,
        }
    }

    pub fn focusable(&self) -> Vec<WidgetId> {
        match self {
            NumberCtl::Presets { combo, spin, .. } => vec![combo.id(), spin.id()],
            other => vec![other.main()],
        }
    }

    pub fn value(&self, ui: &Ui) -> Option<f64> {
        match self {
            NumberCtl::Spin(s) | NumberCtl::Presets { spin: s, .. } => {
                ui.get(*s).map(SpinBox::value)
            }
            NumberCtl::Slider(s) => ui.get(*s).map(Slider::value),
        }
    }

    pub fn is_focused(&self, ui: &Ui) -> bool {
        ui.focused().is_some_and(|f| self.owns(f))
    }

    pub fn set(&self, ui: &mut Ui, value: f64) {
        match self {
            NumberCtl::Spin(s) => {
                ui.update(*s, |w| w.set_value(value));
            }
            NumberCtl::Slider(s) => {
                ui.update(*s, |w| w.set_value(value));
            }
            NumberCtl::Presets { combo, spin, spec } => {
                let at = spec.preset_at(value);
                ui.update(*spin, |w| w.set_value(value));
                ui.update(*combo, |w| {
                    w.set_value(Some(at.unwrap_or(spec.presets.len())))
                });
                ui.set_hidden(*spin, at.is_some());
            }
        }
    }

    pub fn handle(&self, ui: &mut Ui, e: &Event) -> Option<Option<f64>> {
        match (self, e) {
            (NumberCtl::Spin(s), Event::Changed(id)) if s.id() == *id => Some(self.value(ui)),
            (NumberCtl::Slider(s), Event::Changed(id)) if s.id() == *id => Some(self.value(ui)),
            (NumberCtl::Presets { spin, .. }, Event::Changed(id)) if spin.id() == *id => {
                Some(self.value(ui))
            }
            (NumberCtl::Presets { combo, spin, spec }, Event::SelectionChanged(id, i))
                if combo.id() == *id =>
            {
                match spec.presets.get(*i) {
                    Some(p) => {
                        ui.update(*spin, |w| w.set_value(p.value));
                        ui.set_hidden(*spin, true);
                        Some(Some(p.value))
                    }
                    None => {
                        ui.set_hidden(*spin, false);
                        ui.set_focus(Some(spin.id()));
                        Some(None)
                    }
                }
            }
            _ => None,
        }
    }
}

pub struct SubsetCtl {
    row: Id<Container>,
    boxes: Vec<(Id<Checkbox>, String)>,
}

impl SubsetCtl {
    pub fn add(
        ui: &mut Ui,
        parent: impl Into<WidgetId>,
        chosen: &[String],
        names: &[String],
    ) -> SubsetCtl {
        let row = ui.add(
            parent,
            Container::new(),
            Layout::row().gap(Space::Sm).wrap().grow(1.0),
        );
        let mut all: Vec<&String> = names.iter().collect();
        all.extend(chosen.iter().filter(|c| !names.contains(c)));
        let boxes = all
            .into_iter()
            .map(|n| {
                let on = chosen.contains(n);
                (
                    ui.add(row, Checkbox::new(n.clone(), on), Layout::default()),
                    n.clone(),
                )
            })
            .collect();
        SubsetCtl { row, boxes }
    }

    pub fn main(&self) -> WidgetId {
        self.boxes.first().map_or(self.row.id(), |(b, _)| b.id())
    }

    pub fn owns(&self, id: WidgetId) -> bool {
        self.boxes.iter().any(|(b, _)| b.id() == id)
    }

    pub fn focusable(&self) -> Vec<WidgetId> {
        self.boxes.iter().map(|(b, _)| b.id()).collect()
    }

    pub fn value(&self, ui: &Ui) -> Vec<String> {
        self.boxes
            .iter()
            .filter(|(b, _)| ui.get(*b).is_some_and(Checkbox::value))
            .map(|(_, n)| n.clone())
            .collect()
    }

    pub fn set(&self, ui: &mut Ui, chosen: &[String]) {
        for (b, n) in &self.boxes {
            let on = chosen.contains(n);
            ui.update(*b, |w| w.set_value(on));
        }
    }

    pub fn handle(&self, e: &Event) -> bool {
        matches!(e, Event::Toggled(id, _) if self.owns(*id))
    }
}

pub enum ListEdit {
    Typed,
    Removed,
    Added,
}

struct ListRow {
    row: Id<Container>,
    text: Id<TextInput>,
    remove: Id<Button>,
}

pub struct ListCtl {
    rows_box: Id<Container>,
    add: Id<Button>,
    rows: RefCell<Vec<ListRow>>,
}

impl ListCtl {
    pub fn add(ui: &mut Ui, parent: impl Into<WidgetId>, values: &[String]) -> ListCtl {
        let column = ui.add(
            parent,
            Container::new(),
            Layout::column().gap(Space::Sm).grow(1.0),
        );
        let rows_box = ui.add(column, Container::new(), Layout::column().gap(Space::Sm));
        let add = ui.add(
            column,
            Button::new("Add"),
            Layout::default().align_self(Align::Start),
        );
        let ctl = ListCtl {
            rows_box,
            add,
            rows: RefCell::new(Vec::new()),
        };
        ctl.fill(ui, values);
        ctl
    }

    fn push(&self, ui: &mut Ui, value: &str) -> Id<TextInput> {
        let row = ui.add(
            self.rows_box,
            Container::new(),
            Layout::row().gap(Space::Sm),
        );
        let text = ui.add(
            row,
            TextInput::new().with_value(value),
            Layout::default().grow(1.0),
        );
        let remove = ui.add(
            row,
            Button::icon(REMOVE_ICON)
                .tooltip("Remove")
                .style(ButtonStyle::Compact),
            Layout::default(),
        );
        self.rows.borrow_mut().push(ListRow { row, text, remove });
        text
    }

    fn fill(&self, ui: &mut Ui, values: &[String]) {
        for r in self.rows.borrow_mut().drain(..) {
            ui.remove(r.row);
        }
        for v in values {
            self.push(ui, v);
        }
    }

    pub fn main(&self) -> WidgetId {
        self.rows
            .borrow()
            .first()
            .map_or(self.add.id(), |r| r.text.id())
    }

    pub fn owns(&self, id: WidgetId) -> bool {
        id == self.add.id()
            || self
                .rows
                .borrow()
                .iter()
                .any(|r| r.text.id() == id || r.remove.id() == id)
    }

    pub fn focusable(&self) -> Vec<WidgetId> {
        let mut out: Vec<WidgetId> = self
            .rows
            .borrow()
            .iter()
            .flat_map(|r| [r.text.id(), r.remove.id()])
            .collect();
        out.push(self.add.id());
        out
    }

    pub fn value(&self, ui: &Ui) -> Vec<String> {
        self.rows
            .borrow()
            .iter()
            .filter_map(|r| ui.get(r.text))
            .map(|t| t.value().trim().to_string())
            .filter(|t| !t.is_empty())
            .collect()
    }

    pub fn set(&self, ui: &mut Ui, values: &[String]) {
        if self.value(ui) != values {
            self.fill(ui, values);
        }
    }

    pub fn handle(&self, ui: &mut Ui, e: &Event) -> Option<ListEdit> {
        match e {
            Event::Changed(id) if self.rows.borrow().iter().any(|r| r.text.id() == *id) => {
                Some(ListEdit::Typed)
            }
            Event::Clicked(id) if *id == self.add.id() => {
                let text = self.push(ui, "");
                ui.set_focus(Some(text.id()));
                Some(ListEdit::Added)
            }
            Event::Clicked(id) => {
                let at = self
                    .rows
                    .borrow()
                    .iter()
                    .position(|r| r.remove.id() == *id)?;
                let gone = self.rows.borrow_mut().remove(at);
                ui.remove(gone.row);
                Some(ListEdit::Removed)
            }
            _ => None,
        }
    }
}

pub struct Mark {
    dot: Id<Label>,
    reset: Option<Id<Button>>,
}

impl Mark {
    pub fn title(
        ui: &mut Ui,
        label_cell: impl Into<WidgetId>,
        text: &str,
        marks: &[Range<usize>],
    ) -> Mark {
        let m = ui.theme().metrics;
        let row = ui.add(
            label_cell,
            Container::new(),
            Layout::row().gap(Space::Xs).align(Align::Center),
        );
        let slot = ui.add(
            row,
            Container::new(),
            Layout::default().width(m.md).shrink(0.0),
        );
        let dot = ui.add(slot, Label::new(DOT).tone(Tone::Accent), Layout::default());
        ui.set_hidden(dot, true);
        let (bg, fg) = {
            let list = &ui.theme().list;
            (list.selection, list.selection_text)
        };
        let spans = marks
            .iter()
            .map(|r| Span::new(r.clone()).background(bg).color(fg))
            .collect();
        ui.add(
            row,
            Label::new(text).spans(spans).wrap(true),
            Layout::default(),
        );
        Mark { dot, reset: None }
    }

    pub fn with_reset(mut self, ui: &mut Ui, cell: impl Into<WidgetId>) -> Mark {
        let m = ui.theme().metrics;
        let slot = ui.add(
            cell,
            Container::new(),
            Layout::default().width(m.control_h).shrink(0.0),
        );
        let button = ui.add(
            slot,
            Button::icon(RESET_ICON).style(ButtonStyle::Compact),
            Layout::default(),
        );
        ui.set_hidden(button, true);
        self.reset = Some(button);
        self
    }

    pub fn reset_id(&self) -> Option<WidgetId> {
        self.reset.map(|b| b.id())
    }

    pub fn set(&self, ui: &mut Ui, modified: bool, default: &str) {
        ui.set_hidden(self.dot, !modified);
        if let Some(b) = self.reset {
            ui.set_hidden(b, !modified);
            ui.set_tooltip(b, Some(format!("Reset to {default}")));
        }
    }
}

pub fn applies_note(applies: Applies) -> Option<&'static str> {
    match applies {
        Applies::Live => None,
        Applies::Restart => Some("Restart required"),
        Applies::Login => Some("Next login"),
        Applies::Boot => Some("Next boot"),
    }
}
