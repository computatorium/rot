//! Preferences: a modeless dialog whose widgets write `clock.toml`. The
//! file watch then reloads them like any external edit: one path, not two.

use std::cell::RefCell;
use std::rc::Rc;

use rot_ui::{
    Align, ButtonRole, ComboBox, Container, DialogBody, DialogButton, DialogSpec, Event, Id, Label,
    Layout, Space, SpinBox, Switch, TextInput, Ui,
};

use crate::config::{Config, FORMATS};

pub const CLOSE: u32 = 0;

/// The widgets of the open dialog.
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

/// What a widget event asks the app to do.
#[derive(Debug)]
pub enum Change {
    /// Write this key (TOML value syntax).
    Set(&'static str, String),
    /// Read a spin box on the dialog's Ui, then write it.
    Spin(&'static str, Id<SpinBox>),
    /// Read a text field on the dialog's Ui, then write it.
    Text(&'static str, Id<TextInput>),
    /// Wake alarms: turning it on is tried before it is written.
    Wake(bool),
}

/// `"text"` as a TOML string.
pub fn toml_string(s: &str) -> String {
    toml::Value::String(s.to_owned()).to_string()
}

/// What a dialog event changes, if anything.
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

/// The wake switch, to put it back when the user manager refuses.
pub fn wake_switch(ids: &Ids) -> Option<Id<Switch>> {
    ids.wake
}

pub fn dialog(cfg: &Config, ids: &Shared, width: f32) -> DialogSpec {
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
    .width(width)
    .modal(false)
    .button(DialogButton::new(CLOSE, "Close", ButtonRole::Cancel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_quoted_for_toml() {
        for s in ["/usr/share/a b.oga", "a\"b", "back\\slash", "é\nx"] {
            let t: toml::Table = toml::from_str(&format!("v = {}", toml_string(s))).unwrap();
            assert_eq!(t.get("v").and_then(|v| v.as_str()), Some(s));
        }
    }

    #[test]
    fn unrelated_events_change_nothing() {
        let ids = Ids::default();
        assert!(change(&ids, &Event::Cancel).is_none());
    }
}
