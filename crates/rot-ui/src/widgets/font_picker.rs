use crate::widget::{Constraint, MeasureCx, Measured};
use std::time::{Duration, Instant};

use crate::popup::{PopupResult, PopupSpec};
use crate::widget::{
    Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget,
};

use super::combo::{ComboList, paint_dropdown};

const REOPEN_GUARD: Duration = Duration::from_millis(250);

pub struct FontPicker {
    value: String,
    monospace: bool,
    open: bool,
    dismissed: Option<Instant>,
    arrow: super::Glyph,
    choices: Vec<String>,
}

impl FontPicker {
    pub fn new(value: impl Into<String>) -> FontPicker {
        FontPicker {
            value: value.into(),
            monospace: false,
            open: false,
            dismissed: None,
            arrow: super::Glyph::default(),
            choices: Vec::new(),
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
        true
    }

    fn open(&mut self, cx: &mut Cx<'_>) {
        let families = if self.monospace {
            cx.text.monospace_families()
        } else {
            cx.text.families()
        };
        self.choices = families.into_iter().map(|f| f.name).collect();
        if self.choices.is_empty() {
            return;
        }
        let selected = self.choices.iter().position(|f| *f == self.value);
        self.open = true;
        let content = ComboList::families(self.choices.clone(), selected);
        let mut spec = PopupSpec::below(cx.bounds, content);
        spec.min_width = cx.bounds.w();
        cx.open_popup(spec);
        cx.repaint();
    }

    fn choose(&mut self, cx: &mut Cx<'_>, i: usize) {
        if let Some(name) = self.choices.get(i)
            && self.set_value(&name.clone())
        {
            cx.emit(Event::Changed(cx.id));
        }
        cx.repaint();
    }
}

impl Widget for FontPicker {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.button);
        let h = cx.theme.metrics.control_h;
        let b = super::control_baseline(cx, &look, h);
        Measured::from((cx.theme.metrics.form_control_w, h)).with_baseline(b)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let family = (!self.value.is_empty()).then_some(self.value.as_str());
        paint_dropdown(cx, &self.value, family, self.open, &mut self.arrow);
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
            Input::Key(k) if !k.mods.ctrl && !k.mods.shift => {
                let open_key = matches!(k.key, Key::Enter | Key::Space | Key::F(4))
                    || (k.key == Key::Down && k.mods.alt);
                if open_key {
                    if !self.open {
                        self.open(cx);
                    }
                    return true;
                }
                false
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

    fn access(&self) -> Access {
        Access {
            role: Role::ComboBox,
            label: Some("Font".into()),
            value: Some(self.value.clone()),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Text(self.value.clone()))
    }
}
