use crate::widget::{Constraint, MeasureCx, Measured};
use std::rc::Rc;

use rot_text::{Motion, TextLayout};

use crate::edit::{Step, TextEdit};
use crate::geom::{Bounds, PxRect, px, round_step, snap};
use crate::widget::{
    Access, BUTTON_LEFT, CursorShape, Cx, Event, Input, Key, PaintCx, Role, Widget,
};

use super::{control_frame, text_origin};

/// The numeric rules of a spin box, without any UI.
#[derive(Clone, Debug, PartialEq)]
pub struct SpinModel {
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    /// Digits after the point (0 = integers).
    pub decimals: usize,
}

impl SpinModel {
    pub fn new(min: f64, max: f64, value: f64) -> SpinModel {
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        let mut m = SpinModel {
            value: 0.0,
            min,
            max,
            step: 1.0,
            decimals: 0,
        };
        // Only clamped: the decimals are set after construction (builder
        // order), and rounding to the default of 0 here would lose 1.5.
        m.value = value.clamp(m.min, m.max);
        m
    }

    /// `v` rounded to the decimals and clamped to the range.
    pub fn fit(&self, v: f64) -> f64 {
        round_step(v, 10f64.powi(-(self.decimals as i32))).clamp(self.min, self.max)
    }

    /// Set the value; true if it changed.
    pub fn set(&mut self, v: f64) -> bool {
        let v = self.fit(v);
        let changed = v != self.value;
        self.value = v;
        changed
    }

    /// Move by `n` steps (negative = down); true if it changed.
    pub fn step_by(&mut self, n: f64) -> bool {
        self.set(self.value + n * self.step)
    }

    pub fn text(&self) -> String {
        format!("{:.*}", self.decimals, self.value)
    }

    /// May `c` be typed into `existing`?
    pub fn accepts(&self, c: char, existing: &str) -> bool {
        match c {
            '0'..='9' => true,
            '.' => self.decimals > 0 && !existing.contains('.'),
            '-' => self.min < 0.0 && !existing.contains('-'),
            _ => false,
        }
    }

    /// Value of typed text (`None` for empty or malformed text).
    pub fn parse(&self, text: &str) -> Option<f64> {
        let t = text.trim();
        if t.is_empty() || t == "-" || t == "." || t == "-." {
            return None;
        }
        t.parse::<f64>().ok().filter(|v| v.is_finite())
    }

    /// Take typed text as the new value, clamped to the range. Unparseable
    /// text leaves the value alone. True if the value changed.
    pub fn commit(&mut self, text: &str) -> bool {
        match self.parse(text) {
            Some(v) => self.set(v),
            None => false,
        }
    }
}

/// Number field with ▲/▼ buttons: type a value (digits, point, minus where
/// allowed), Up/Down/PageUp/PageDown/wheel step it, everything is clamped
/// to `[min, max]`. Emits [`Event::Changed`] when the value changes and
/// [`Event::Submitted`] on Enter.
pub struct SpinBox {
    model: SpinModel,
    edit: TextEdit,
    editing: bool,
    layout: Option<Rc<TextLayout>>,
    /// Text origin of the last paint (logical).
    origin: f32,
    suffix: String,
    /// The value and suffix as shown when not editing.
    display: String,
    arrows: [super::Glyph; 2],
}

/// Page step in steps.
const PAGE_STEPS: f64 = 10.0;

impl SpinBox {
    pub fn new(min: f64, max: f64, value: f64) -> SpinBox {
        let model = SpinModel::new(min, max, value);
        let mut b = SpinBox {
            edit: TextEdit::new(model.text()),
            model,
            editing: false,
            layout: None,
            origin: 0.0,
            suffix: String::new(),
            display: String::new(),
            arrows: Default::default(),
        };
        b.sync_text();
        b
    }
    pub fn step(mut self, s: f64) -> SpinBox {
        self.model.step = s.max(f64::EPSILON);
        self
    }
    pub fn decimals(mut self, d: usize) -> SpinBox {
        self.model.decimals = d;
        self.model.value = self.model.fit(self.model.value);
        self.sync_text();
        self
    }
    /// Unit shown after the number when not editing (`" px"`).
    pub fn suffix(mut self, s: impl Into<String>) -> SpinBox {
        self.suffix = s.into();
        self.sync_text();
        self
    }
    pub fn value(&self) -> f64 {
        self.model.value
    }
    /// True if it changed.
    pub fn set_value(&mut self, v: f64) -> bool {
        let changed = self.model.set(v);
        if changed && !self.editing {
            self.sync_text();
        }
        changed
    }
    pub fn model(&self) -> &SpinModel {
        &self.model
    }

    /// Load the model's text into the editor and rebuild `display`.
    fn sync_text(&mut self) {
        let text = self.model.text();
        self.display.clear();
        self.display.push_str(&text);
        self.display.push_str(&self.suffix);
        self.edit.set_text(text);
    }

    fn commit(&mut self, cx: &mut Cx<'_>) {
        let t = self.edit.text().to_string();
        if self.model.commit(&t) {
            cx.emit(Event::Changed(cx.id));
        }
        self.sync_text();
        cx.repaint();
    }

    fn bump(&mut self, cx: &mut Cx<'_>, n: f64) {
        // Typed text counts before stepping.
        let t = self.edit.text().to_string();
        let mut changed = self.model.commit(&t);
        changed |= self.model.step_by(n);
        self.sync_text();
        if self.editing {
            self.edit.select_all();
        }
        if changed {
            cx.emit(Event::Changed(cx.id));
        }
        cx.repaint();
    }

    /// (up button, down button) physical rectangles of a box.
    fn buttons(b: Bounds, s: f32, control_h: f32, bevel_px: i32) -> (PxRect, PxRect) {
        let r = snap(b, s).inset(bevel_px);
        let w = px(control_h * 0.7, s);
        let x0 = r.x1 - w;
        let mid = r.y0 + r.h() / 2;
        (
            PxRect::new(x0, r.y0, r.x1, mid),
            PxRect::new(x0, mid, r.x1, r.y1),
        )
    }
}

impl Widget for SpinBox {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let h = cx.theme.metrics.control_h;
        let look = cx.look(&cx.theme.input);
        Measured::from((h * 3.5, h)).with_baseline(super::control_baseline(cx, &look, h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.input);
        let btn = cx.look(&cx.theme.button);
        let s = cx.scale;
        let m = cx.theme.metrics;
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let inner = control_frame(cx, &look, cx.px, false);
        let bevel = cx.line(m.bevel);
        // Buttons live inside the bevel (not the focus ring).
        let (up, down) = SpinBox::buttons(cx.bounds, s, m.control_h, bevel);
        for (r, is_up) in [(up, true), (down, false)] {
            if let Some(bg) = btn.bg {
                cx.painter.fill(r, bg);
            }
            cx.painter
                .bevel(r, bevel, true, btn.bevel_light, btn.bevel_dark);
            if let Some(g) = self.arrows.get_mut(usize::from(!is_up)) {
                g.draw(cx.painter, r, btn.fg, None, |w, h| {
                    let mut pb = tiny_skia::PathBuilder::new();
                    let (cxm, cym) = (w / 2.0, h / 2.0);
                    let a = (w.min(h) * 0.22).max(2.0);
                    if is_up {
                        pb.move_to(cxm - a, cym + a * 0.5);
                        pb.line_to(cxm + a, cym + a * 0.5);
                        pb.line_to(cxm, cym - a * 0.5);
                    } else {
                        pb.move_to(cxm - a, cym - a * 0.5);
                        pb.line_to(cxm + a, cym - a * 0.5);
                        pb.line_to(cxm, cym + a * 0.5);
                    }
                    pb.close();
                    pb.finish()
                });
            }
        }
        // Text.
        let text = if self.editing {
            self.edit.text()
        } else {
            &self.display
        };
        let l = cx
            .text
            .layout_cached(text, cx.theme.text_style(&look), None, s);
        self.layout = Some(Rc::clone(&l));
        let l = &*l;
        let area = PxRect::new(inner.x0, inner.y0, up.x0, inner.y1);
        let pad = px(look.pad_x, s);
        let (tx, ty) = text_origin(cx.bounds, area, pad, l, s);
        self.origin = tx / s;
        let clip = cx.painter.clip();
        cx.painter.set_clip(clip.intersect(&area));
        cx.painter.text(cx.text, l, tx, ty, look.fg);
        if self.editing && self.edit.has_selection() {
            l.selection_rects_with(self.edit.selection(), |r| {
                let rp = super::rect_at(tx, ty, &r, s);
                cx.painter.fill(rp, look.selection);
                cx.painter.set_clip(clip.intersect(&area).intersect(&rp));
                cx.painter.text(cx.text, l, tx, ty, look.selection_text);
                cx.painter.set_clip(clip.intersect(&area));
            });
        } else if self.editing && cx.focused && cx.window_focused {
            let c = l.caret(self.edit.caret());
            let x = super::at_px(tx, c.x, s);
            cx.painter.fill(
                PxRect::new(x, area.y0 + bevel, x + cx.line(1.0), area.y1 - bevel),
                look.fg,
            );
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::FocusIn => {
                self.editing = true;
                self.sync_text();
                self.edit.select_all();
                cx.repaint();
                false
            }
            Input::FocusOut => {
                if self.editing {
                    self.commit(cx);
                }
                self.editing = false;
                cx.repaint();
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                let bevel = px(cx.theme.metrics.bevel, cx.scale).max(1);
                let (up, down) =
                    SpinBox::buttons(cx.bounds, cx.scale, cx.theme.metrics.control_h, bevel);
                let (ix, iy) = (px(*x, cx.scale), px(*y, cx.scale));
                let hit = |r: PxRect| ix >= r.x0 && ix < r.x1 && iy >= r.y0 && iy < r.y1;
                if hit(up) {
                    self.bump(cx, 1.0);
                } else if hit(down) {
                    self.bump(cx, -1.0);
                } else if let Some(l) = &self.layout {
                    let i = l.hit(*x - self.origin, 0.0);
                    if self.editing {
                        self.edit.set_caret(i.min(self.edit.text().len()), false);
                    }
                    cx.repaint();
                }
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => true,
            Input::Scroll { dy, steps120_y, .. } => {
                // Wheel up (negative) increases.
                let n = if *steps120_y != 0 {
                    -f64::from(*steps120_y) / 120.0
                } else if *dy != 0.0 {
                    -f64::from(dy.signum())
                } else {
                    return false;
                };
                self.bump(cx, n);
                true
            }
            Input::Key(k) if self.editing => {
                let m = k.mods;
                match k.key {
                    Key::Up if !m.ctrl && !m.alt => self.bump(cx, 1.0),
                    Key::Down if !m.ctrl && !m.alt => self.bump(cx, -1.0),
                    Key::PageUp => self.bump(cx, PAGE_STEPS),
                    Key::PageDown => self.bump(cx, -PAGE_STEPS),
                    Key::Enter => {
                        self.commit(cx);
                        self.edit.select_all();
                        cx.emit(Event::Submitted(cx.id));
                    }
                    Key::Escape => {
                        if self.edit.text() == self.model.text() {
                            return false;
                        }
                        self.sync_text();
                        self.edit.select_all();
                        cx.repaint();
                    }
                    Key::Left | Key::Right | Key::Home | Key::End => {
                        let ext = m.shift;
                        match k.key {
                            Key::Home => self.edit.step(Step::Start, ext),
                            Key::End => self.edit.step(Step::End, ext),
                            key => {
                                if !ext && self.edit.has_selection() {
                                    let r = self.edit.selection();
                                    self.edit.set_caret(
                                        if key == Key::Left { r.start } else { r.end },
                                        false,
                                    );
                                } else if let Some(l) = &self.layout {
                                    let mo = if key == Key::Left {
                                        Motion::Left
                                    } else {
                                        Motion::Right
                                    };
                                    let i = l.move_caret(self.edit.caret(), mo);
                                    self.edit.set_caret(i, ext);
                                }
                            }
                        }
                        cx.repaint();
                    }
                    Key::Backspace => {
                        self.edit.backspace(false);
                        cx.repaint();
                    }
                    Key::Delete => {
                        self.edit.delete(false);
                        cx.repaint();
                    }
                    Key::Char('a') if m.ctrl && !m.alt => {
                        self.edit.select_all();
                        cx.repaint();
                    }
                    _ => {
                        if m.ctrl || m.alt || m.logo {
                            return false;
                        }
                        let Some(t) = &k.text else { return false };
                        let mut any = false;
                        for c in t.chars() {
                            // The selection is replaced, so judge the rest.
                            let rest: String = {
                                let r = self.edit.selection();
                                let full = self.edit.text();
                                format!("{}{}", &full[..r.start], &full[r.end..])
                            };
                            if self.model.accepts(c, &rest) {
                                self.edit.insert(&c.to_string());
                                any = true;
                            }
                        }
                        if !any {
                            // Typing something else is still "used": no
                            // shortcuts leak into a number field.
                            return !t.chars().any(char::is_control);
                        }
                        cx.repaint();
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        CursorShape::Text
    }

    fn invalidate(&mut self) {
        self.layout = None;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::SpinButton,
            value: Some(self.display.clone()),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Number(self.model.value))
    }
}

