use rot_desktop::session::Leave;
use rot_ui::{
    Align, Button, ButtonStyle, ComboBox, Container, Elide, Event, Id, Justify, Label, Layout,
    LookOverride, Slider, Space, Switch, TextInput, TextRole, Tone, Ui, WidgetId,
};

use crate::overlay::frame_root;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Leave(Leave),
    Confirm,
    Back,
    Settings(&'static str),
    Wifi,
    Airplane,
    Ap(String),
    Password,
    Join,
    Vpn(String),
    Profile,
    Brightness,
    Output,
    OutputVolume,
    MicMute,
    Stream(u32),
    BtPower,
    BtDevice(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Heading(String),
    Section(String),
    Note(String, Tone),
    Switch(Key, String, bool),
    Slider(Key, String, f64, f64),
    Choice(Key, String, Vec<String>, Option<usize>),
    Item {
        key: Option<Key>,
        label: String,
        detail: String,
        action: String,
    },
    Action(Key, String, &'static str),
    Password,
    Buttons(Vec<(Key, String, ButtonStyle)>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Click,
    Toggle(bool),
    Value(f64),
    Pick(usize),
}

#[derive(Default)]
pub struct Rendered {
    rows: Vec<Row>,
    keys: Vec<(WidgetId, Key)>,
    sliders: Vec<(Id<Slider>, f64)>,
    password: Option<Id<TextInput>>,
}

fn shape(rows: &[Row]) -> Vec<Row> {
    rows.iter()
        .map(|r| match r {
            Row::Slider(k, l, _, max) => Row::Slider(k.clone(), l.clone(), 0.0, *max),
            other => other.clone(),
        })
        .collect()
}

fn strong(ui: &mut Ui, id: impl Into<WidgetId>, role: TextRole) {
    ui.set_look(
        id,
        LookOverride {
            text: Some(role),
            ..LookOverride::default()
        },
    );
}

impl Rendered {
    pub fn show(&mut self, ui: &mut Ui, rows: Vec<Row>) {
        if shape(&rows) == shape(&self.rows) {
            self.refresh(ui, &rows);
            self.rows = rows;
            return;
        }
        let focused = ui
            .focused()
            .and_then(|f| self.keys.iter().find(|(w, _)| *w == f))
            .map(|(_, k)| k.clone());
        for child in ui.children(ui.root()).to_vec() {
            ui.remove(child);
        }
        frame_root(
            ui,
            Layout::column()
                .pad(Space::Md)
                .gap(Space::Sm)
                .align(Align::Stretch),
        );
        self.keys.clear();
        self.sliders.clear();
        self.password = None;
        let root = ui.root();
        for row in &rows {
            self.add(ui, root, row);
        }
        let target = focused
            .and_then(|k| self.keys.iter().find(|(_, x)| *x == k))
            .or_else(|| {
                self.keys
                    .iter()
                    .find(|(_, k)| matches!(k, Key::Password | Key::Back))
            })
            .or_else(|| self.keys.first())
            .map(|(w, _)| *w);
        ui.set_focus(target);
        self.rows = rows;
    }

    fn refresh(&mut self, ui: &mut Ui, rows: &[Row]) {
        let focused = ui.focused();
        let values = rows.iter().filter_map(|r| match r {
            Row::Slider(_, _, v, _) => Some(*v),
            _ => None,
        });
        for ((id, shown), v) in self.sliders.iter_mut().zip(values) {
            if *shown != v && focused != Some(id.id()) {
                ui.update(*id, |s| s.set_value(v));
                *shown = v;
            }
        }
    }

    fn add(&mut self, ui: &mut Ui, parent: WidgetId, row: &Row) {
        let label_w = ui.theme().metrics.value_w;
        match row {
            Row::Heading(t) => {
                let l = ui.add(
                    parent,
                    Label::new(t.clone()).elide(Elide::End),
                    Layout::default(),
                );
                strong(ui, l, TextRole::Strong);
            }
            Row::Section(t) => {
                let l = ui.add(
                    parent,
                    Label::new(t.clone()).tone(Tone::Muted).elide(Elide::End),
                    Layout::default(),
                );
                strong(ui, l, TextRole::Caption);
            }
            Row::Note(t, tone) => {
                ui.add(
                    parent,
                    Label::new(t.clone()).wrap(true).tone(*tone),
                    Layout::default(),
                );
            }
            Row::Switch(k, label, on) => {
                let w = ui.add(parent, Switch::new(label.clone(), *on), Layout::default());
                self.keys.push((w.id(), k.clone()));
            }
            Row::Slider(k, label, v, max) => {
                let line = ui.add(
                    parent,
                    Container::new(),
                    Layout::row().gap(Space::Sm).align(Align::Center),
                );
                ui.add(
                    line,
                    Label::new(label.clone()).elide(Elide::End),
                    Layout::default().shrink(0.0).width(label_w),
                );
                let s = ui.add(
                    line,
                    Slider::new(0.0, *max, *v).step(1.0).page(10.0).unit("%"),
                    Layout::default().grow(1.0),
                );
                self.keys.push((s.id(), k.clone()));
                self.sliders.push((s, *v));
            }
            Row::Choice(k, label, items, chosen) => {
                let line = ui.add(
                    parent,
                    Container::new(),
                    Layout::row().gap(Space::Sm).align(Align::Center),
                );
                ui.add(
                    line,
                    Label::new(label.clone()).elide(Elide::End),
                    Layout::default().shrink(0.0).width(label_w),
                );
                let c = ui.add(
                    line,
                    ComboBox::new(items.clone(), *chosen),
                    Layout::default().grow(1.0),
                );
                self.keys.push((c.id(), k.clone()));
            }
            Row::Item {
                key,
                label,
                detail,
                action,
            } => {
                let line = ui.add(
                    parent,
                    Container::new(),
                    Layout::row().gap(Space::Sm).align(Align::Center),
                );
                let text = ui.add(
                    line,
                    Container::new(),
                    Layout::column().grow(1.0).shrink(1.0),
                );
                ui.add(
                    text,
                    Label::new(label.clone()).elide(Elide::End),
                    Layout::default(),
                );
                if !detail.is_empty() {
                    ui.add(
                        text,
                        Label::new(detail.clone())
                            .tone(Tone::Muted)
                            .elide(Elide::End),
                        Layout::default(),
                    );
                }
                if let Some(k) = key {
                    let b = ui.add(
                        line,
                        Button::new(action.clone()).style(ButtonStyle::Compact),
                        Layout::default().shrink(0.0),
                    );
                    self.keys.push((b.id(), k.clone()));
                }
            }
            Row::Action(k, label, icon) => {
                let b = ui.add(
                    parent,
                    Button::icon(*icon).caption(label.clone()),
                    Layout::default(),
                );
                self.keys.push((b.id(), k.clone()));
            }
            Row::Password => {
                let line = ui.add(
                    parent,
                    Container::new(),
                    Layout::row().gap(Space::Sm).align(Align::Center),
                );
                let field = ui.add(
                    line,
                    TextInput::password().placeholder("Password"),
                    Layout::default().grow(1.0),
                );
                self.keys.push((field.id(), Key::Password));
                self.password = Some(field);
                let b = ui.add(
                    line,
                    Button::new("Connect").style(ButtonStyle::Primary),
                    Layout::default().shrink(0.0),
                );
                self.keys.push((b.id(), Key::Join));
            }
            Row::Buttons(list) => {
                let line = ui.add(
                    parent,
                    Container::new(),
                    Layout::row().gap(Space::Sm).justify(Justify::End),
                );
                for (k, label, style) in list {
                    let b = ui.add(
                        line,
                        Button::new(label.clone()).style(*style),
                        Layout::default(),
                    );
                    self.keys.push((b.id(), k.clone()));
                }
            }
        }
    }

    pub fn input(&self, ui: &Ui, e: &Event) -> Option<(Key, Input)> {
        let (w, input) = match e {
            Event::Clicked(w) => (*w, Input::Click),
            Event::Submitted(w) => (*w, Input::Click),
            Event::Toggled(w, on) => (*w, Input::Toggle(*on)),
            Event::SelectionChanged(w, i) => (*w, Input::Pick(*i)),
            Event::Changed(w) => {
                let (id, _) = self.sliders.iter().find(|(s, _)| s.id() == *w)?;
                (*w, Input::Value(ui.get(*id)?.value()))
            }
            _ => return None,
        };
        let key = self.keys.iter().find(|(x, _)| *x == w)?.1.clone();
        let key = if key == Key::Password { Key::Join } else { key };
        Some((key, input))
    }

    pub fn secret(&self, ui: &Ui) -> Option<rot_sys::secret::Secret> {
        let field = ui.get(self.password?)?;
        Some(rot_sys::secret::Secret::new(field.value().to_string()))
    }
}
