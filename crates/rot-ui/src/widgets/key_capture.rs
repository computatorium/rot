use rot_text::TextLayout;

use crate::shortcut::{Chord, Shortcuts};
use crate::widget::{
    Access, BUTTON_LEFT, Constraint, Cx, Event, Input, Key, MeasureCx, Measured, PaintCx, Role,
    Widget,
};

use super::{control_frame, text_origin};

const PROMPT: &str = "Press a key combination";
const UNBOUND: &str = "Not set";

pub struct KeyCapture {
    chord: String,
    command: String,
    registry: Shortcuts,
    capturing: bool,
    conflict: Option<String>,
    cache: Option<TextLayout>,
}

impl KeyCapture {
    pub fn new(chord: impl Into<String>) -> KeyCapture {
        KeyCapture {
            chord: chord.into(),
            command: String::new(),
            registry: Shortcuts::default(),
            capturing: false,
            conflict: None,
            cache: None,
        }
    }

    pub fn command(mut self, name: impl Into<String>) -> KeyCapture {
        self.command = name.into();
        self
    }

    pub fn registry(mut self, shortcuts: Shortcuts) -> KeyCapture {
        self.registry = shortcuts;
        self
    }

    pub fn value(&self) -> &str {
        &self.chord
    }

    pub fn set_value(&mut self, chord: impl Into<String>) -> bool {
        let chord = chord.into();
        if chord == self.chord {
            return false;
        }
        self.chord = chord;
        self.conflict = None;
        self.cache = None;
        true
    }

    pub fn is_capturing(&self) -> bool {
        self.capturing
    }

    pub fn conflict(&self) -> Option<&str> {
        self.conflict.as_deref()
    }

    pub fn begin(&mut self) {
        self.capturing = true;
        self.conflict = None;
        self.cache = None;
    }

    pub fn cancel(&mut self) {
        if self.capturing {
            self.capturing = false;
            self.cache = None;
        }
    }

    pub fn press(&mut self, k: &crate::widget::KeyPress) -> Capture {
        if !self.capturing {
            return Capture::Ignored;
        }
        let bare = !k.mods.ctrl && !k.mods.alt && !k.mods.shift && !k.mods.logo;
        if k.key == Key::Escape && bare {
            self.cancel();
            return Capture::Cancelled;
        }
        self.cache = None;
        if k.key == Key::Backspace && bare {
            self.capturing = false;
            self.chord.clear();
            return Capture::Changed;
        }
        let Some(chord) = Chord::of(k) else {
            return Capture::Waiting;
        };
        self.capturing = false;
        if let Some(owner) = self.registry.owner_of(&chord)
            && owner != self.command
        {
            self.conflict = Some(format!("{chord} is already bound to {owner}"));
            return Capture::Conflict;
        }
        self.chord = chord.to_string();
        Capture::Changed
    }

    fn shown(&self) -> &str {
        if self.capturing {
            PROMPT
        } else if self.chord.is_empty() {
            UNBOUND
        } else {
            &self.chord
        }
    }

    fn text(&mut self, ts: &mut rot_text::TextSystem, theme: &crate::Theme, scale: f32) {
        if self.cache.as_ref().is_none_or(|l| l.scale() != scale) {
            let style = theme.text_style(&theme.button);
            self.cache = Some(ts.layout(self.shown(), style, None, scale));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capture {
    Ignored,
    Waiting,
    Cancelled,
    Changed,
    Conflict,
}

impl Widget for KeyCapture {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.button);
        self.text(cx.text, cx.theme, cx.scale);
        let h = cx.theme.metrics.control_h;
        let wanted = cx
            .text
            .layout_cached(PROMPT, cx.theme.text_style(&look), None, cx.scale)
            .width()
            .ceil();
        let tw = self.cache.as_ref().map_or(0.0, |l| l.width().ceil());
        let m = Measured::from(((tw.max(wanted) + 2.0 * look.pad_x).max(h * 4.0), h));
        match self.cache.as_ref() {
            Some(l) => m.with_baseline(super::centred_baseline(h, l)),
            None => m,
        }
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.button);
        let bg = if self.capturing {
            look.bg_pressed
        } else if cx.hovered {
            look.bg_hover
        } else {
            look.bg
        };
        if let Some(bg) = bg {
            cx.painter.fill(cx.px, bg);
        }
        control_frame(cx, &look, cx.px, self.capturing);
        self.text(cx.text, cx.theme, cx.scale);
        let Some(l) = self.cache.as_ref() else {
            return;
        };
        let tw = crate::geom::px(l.width(), cx.scale);
        let pad = ((cx.px.w() - tw) / 2).max(0);
        let (x, y) = text_origin(cx.bounds, cx.px, pad, l, cx.scale);
        cx.painter.text(cx.text, l, x, y, look.fg);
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
            } => true,
            Input::Release {
                button: BUTTON_LEFT,
                inside,
                ..
            } => {
                if *inside && !self.capturing {
                    self.begin();
                    cx.repaint();
                }
                true
            }
            Input::Key(k) if self.capturing => {
                match self.press(k) {
                    Capture::Changed | Capture::Conflict => cx.emit(Event::Changed(cx.id)),
                    Capture::Ignored | Capture::Waiting | Capture::Cancelled => {}
                }
                cx.repaint();
                true
            }
            Input::Key(k)
                if matches!(k.key, Key::Space | Key::Enter) && !k.mods.ctrl && !k.mods.alt =>
            {
                self.begin();
                cx.repaint();
                true
            }
            Input::FocusOut => {
                self.cancel();
                cx.repaint();
                false
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn wants_global_keys(&self) -> bool {
        self.capturing
    }

    fn invalidate(&mut self) {
        self.cache = None;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Button,
            label: Some(self.shown().to_string()),
            value: Some(self.chord.clone()),
            ..Access::default()
        }
    }
}
