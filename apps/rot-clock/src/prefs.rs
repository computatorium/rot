use std::cell::RefCell;
use std::rc::Rc;

use rot_ui::{
    Align, ButtonRole, ComboBox, Container, DialogBody, DialogButton, DialogSpec, Event, Id, Label,
    Layout, Space, SpinBox, Switch, TextInput, Ui,
};

use crate::config::{Config, FORMATS};

pub const CLOSE: u32 = 0;

#[derive(Default)]
pub struct Ids {
    seconds: Option<Id<Switch>>,
    wake: Option<Id<Switch>>,
    format: Option<Id<ComboBox>>,
    sound: Option<Id<TextInput>>,
    ring: Option<Id<SpinBox>>,
    snooze: Option<Id<SpinBox>>,
}

pub type Shared = Rc<RefCell<Ids>>;

pub fn shared() -> Shared {
    Rc::new(RefCell::new(Ids::default()))
}

#[derive(Debug)]
pub enum Change {
    Set(&'static str, String),

    Spin(&'static str, Id<SpinBox>),

    Text(&'static str, Id<TextInput>),

    Wake(bool),
}

pub fn toml_string(s: &str) -> String {
    toml::Value::String(s.to_owned()).to_string()
}

pub fn change(ids: &Ids, e: &Event) -> Option<Change> {
    match e {
        Event::Toggled(w, on) if ids.seconds.is_some_and(|i| *w == i) => {
            Some(Change::Set("seconds", on.to_string()))
        }
        Event::Toggled(w, on) if ids.wake.is_some_and(|i| *w == i) => Some(Change::Wake(*on)),
        Event::SelectionChanged(w, i) if ids.format.is_some_and(|f| *w == f) => FORMATS
            .get(*i)
            .map(|f| Change::Set("format", toml_string(f))),
        Event::Changed(w) => {
            if let Some(i) = ids.ring.filter(|i| *w == *i) {
                Some(Change::Spin("ring_minutes", i))
            } else {
                ids.snooze
                    .filter(|i| *w == *i)
                    .map(|i| Change::Spin("snooze_minutes", i))
            }
        }
        Event::FocusLost(w) => ids
            .sound
            .filter(|i| *w == *i)
            .map(|i| Change::Text("sound", i)),
        _ => None,
    }
}

pub fn wake_switch(ids: &Ids) -> Option<Id<Switch>> {
    ids.wake
}

pub fn dialog(cfg: &Config, ids: &Shared) -> DialogSpec {
    let (c, ids) = (cfg.clone(), ids.clone());
    DialogSpec::new(
        "Clock preferences",
        DialogBody::Custom(Box::new(move |ui, body| {
            let m = ui.theme().metrics;
            let grid = ui.add(
                body,
                Container::new(),
                Layout::grid(2).gap(Space::Sm).align(Align::Center),
            );
            let row = |ui: &mut Ui, text: &str| {
                ui.add(
                    grid,
                    Label::new(text),
                    Layout::default().width(m.form_label_w),
                );
            };
            let mut i = ids.borrow_mut();
            row(ui, "World clocks");
            i.seconds = Some(ui.add(
                grid,
                Switch::new("Show seconds", c.clock.seconds),
                Layout::default().width(m.form_control_w),
            ));
            row(ui, "Time format");
            let fmt = FORMATS
                .iter()
                .position(|f| *f == c.clock.format)
                .or(Some(0));
            i.format = Some(ui.add(
                grid,
                ComboBox::new(["As the locale writes it", "24-hour", "12-hour"], fmt),
                Layout::default().width(m.form_control_w),
            ));
            row(ui, "Ring sound");
            i.sound = Some(ui.add(
                grid,
                TextInput::new().with_value(c.clock.sound.clone()),
                Layout::default().width(m.form_control_w),
            ));
            row(ui, "Ring for");
            i.ring = Some(
                ui.add(
                    grid,
                    SpinBox::new(1.0, 60.0, f64::from(c.clock.ring_minutes))
                        .step(1.0)
                        .suffix(" min"),
                    Layout::default().align_self(Align::Start),
                ),
            );
            row(ui, "Snooze");
            i.snooze = Some(
                ui.add(
                    grid,
                    SpinBox::new(1.0, 60.0, f64::from(c.clock.snooze_minutes))
                        .step(1.0)
                        .suffix(" min"),
                    Layout::default().align_self(Align::Start),
                ),
            );
            row(ui, "Alarms");
            i.wake = Some(ui.add(
                grid,
                Switch::new("Wake the computer from suspend", c.clock.wake_system),
                Layout::default().width(m.form_control_w),
            ));
        })),
    )
    .modal(false)
    .button(DialogButton::new(CLOSE, "Close", ButtonRole::Cancel))
}
