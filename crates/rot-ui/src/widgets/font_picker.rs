use crate::popup::PopupSpec;
use crate::widget::{
    Access, Constraint, Cx, Event, Input, MeasureCx, Measured, PaintCx, Role, Widget,
};

use super::combo::{ComboList, Dropdown, Step, step_index};

const MISSING: &str = "not in the list";

pub struct FontPicker {
    value: String,
    monospace: bool,
    dropdown: Dropdown,
    choices: Vec<String>,
    installed: Option<bool>,
}

impl FontPicker {
    pub fn new(value: impl Into<String>) -> FontPicker {
        FontPicker {
            value: value.into(),
            monospace: false,
            dropdown: Dropdown::default(),
            choices: Vec::new(),
            installed: None,
        }
    }

    pub fn monospace(mut self, on: bool) -> FontPicker {
        self.monospace = on;
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, value: &str) -> bool {
        if self.value == value {
            return false;
        }
        self.value = value.to_string();
        self.installed = None;
        true
    }

    fn families(&self, text: &mut rot_text::TextSystem) -> Vec<String> {
        let all = if self.monospace {
            text.monospace_families()
        } else {
            text.families()
        };
        all.into_iter().map(|f| f.name).collect()
    }

    fn open(&mut self, cx: &mut Cx<'_>) {
        self.choices = self.families(cx.text);
        if self.choices.is_empty() {
            return;
        }
        let selected = self.choices.iter().position(|f| *f == self.value);
        self.dropdown.opened();
        let content = ComboList::families(self.choices.clone(), selected);
        let mut spec = PopupSpec::below(cx.bounds, content);
        spec.min_width = cx.bounds.w();
        cx.open_popup(spec);
        cx.repaint();
    }

    fn choose(&mut self, cx: &mut Cx<'_>, name: Option<String>) {
        if let Some(name) = name
            && self.set_value(&name)
        {
            cx.emit(Event::Changed(cx.id));
        }
        cx.repaint();
    }
}

impl Widget for FontPicker {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let w = cx.theme.metrics.form_control_w;
        Dropdown::measured(cx, |_| w)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let installed = match self.installed {
            Some(known) => known,
            None => {
                let known = self.value.is_empty() || self.families(cx.text).contains(&self.value);
                self.installed = Some(known);
                known
            }
        };
        if installed {
            let family = (!self.value.is_empty()).then_some(self.value.as_str());
            self.dropdown.paint(cx, &self.value, family);
        } else {
            let text = format!("{} ({MISSING})", self.value);
            self.dropdown.paint(cx, &text, None);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match self.dropdown.handle(cx, ev) {
            Step::Open => {
                self.open(cx);
                true
            }
            Step::Choose(i) => {
                let name = self.choices.get(i).cloned();
                self.choose(cx, name);
                true
            }
            Step::Used => true,
            Step::Ignored => match ev {
                Input::Key(k) if !k.mods.ctrl && !k.mods.alt => {
                    let names = self.families(cx.text);
                    let current = names.iter().position(|f| *f == self.value);
                    match step_index(k.key, current, names.len()) {
                        Some(i) => {
                            self.choose(cx, names.into_iter().nth(i));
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

    fn invalidate(&mut self) {
        self.installed = None;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::ComboBox,
            value: Some(self.value.clone()),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Text(self.value.clone()))
    }
}
