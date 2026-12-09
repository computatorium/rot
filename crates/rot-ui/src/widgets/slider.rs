use crate::widget::{Constraint, MeasureCx, Measured};

use crate::geom::{PxRect, px, snap};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

use super::{text_origin, within};

/// `v` clamped to `[min, max]` and rounded to the nearest `step` from `min`
/// (the last step may fall short of `max`; `max` itself is always
/// reachable).
pub fn snap_to_step(v: f64, min: f64, max: f64, step: f64) -> f64 {
    let v = v.clamp(min, max);
    if step <= 0.0 {
        return v;
    }
    let n = ((v - min) / step).round();
    let s = min + n * step;
    // Remove float noise (0.1 * 3), then keep inside the range.
    let s = ((s * 1e9).round() / 1e9).clamp(min, max);
    // `max` is always reachable even when the grid does not hit it.
    if (max - v).abs() < (s - v).abs() {
        max
    } else {
        s
    }
}

/// Thumb start (physical px from the track start) for a value fraction.
pub fn thumb_pos(frac: f64, track: i32, thumb: i32) -> i32 {
    let free = (track - thumb).max(0);
    (frac.clamp(0.0, 1.0) * f64::from(free)).round() as i32
}

/// Value fraction for a thumb *centre* at `x` px from the track start.
pub fn frac_at(x: i32, track: i32, thumb: i32) -> f64 {
    let free = (track - thumb).max(0);
    if free == 0 {
        return 0.0;
    }
    (f64::from(x - thumb / 2) / f64::from(free)).clamp(0.0, 1.0)
}

/// Marks made valid for a slider over `[min, max]`: finite, inside the
/// range, ascending, without repeats.
fn clean_marks(mut m: Vec<f64>, min: f64, max: f64) -> Vec<f64> {
    m.retain(|v| v.is_finite() && (min..=max).contains(v));
    m.sort_by(f64::total_cmp);
    m.dedup();
    m
}

/// Horizontal slider with keyboard steps, page steps and a value label.
/// Emits [`Event::Changed`] on every change and [`Event::Submitted`] when a
/// drag or a key or wheel adjustment ends (seek bars act on that, not on
/// every step of a drag). Optional marks (chapters) show as ticks on the
/// track.
pub struct Slider {
    min: f64,
    max: f64,
    value: f64,
    step: f64,
    page: f64,
    decimals: usize,
    unit: String,
    show_value: bool,
    marks: Vec<f64>,
    /// Distance from the thumb centre to the grab point while dragging.
    drag: Option<i32>,
    /// Width reserved for the value label (logical px).
    label_w: f32,
    /// The label texts: the value, and the two ends that size the column.
    /// Rebuilt when the value, `decimals` or `unit` change.
    texts: [String; 3],
}

impl Slider {
    pub fn new(min: f64, max: f64, value: f64) -> Slider {
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        let mut s = Slider {
            min,
            max,
            value: value.clamp(min, max),
            step: 1.0,
            page: 10.0,
            decimals: 0,
            unit: String::new(),
            show_value: true,
            marks: Vec::new(),
            drag: None,
            label_w: 0.0,
            texts: Default::default(),
        };
        s.refresh_texts();
        s
    }
    pub fn step(mut self, step: f64) -> Slider {
        self.step = step.max(f64::EPSILON);
        self.value = snap_to_step(self.value, self.min, self.max, self.step);
        self.refresh_texts();
        self
    }
    /// Step of PageUp/PageDown.
    pub fn page(mut self, page: f64) -> Slider {
        self.page = page.max(self.step);
        self
    }
    /// Digits after the point in the value label.
    pub fn decimals(mut self, d: usize) -> Slider {
        self.decimals = d;
        self.refresh_texts();
        self
    }
    /// Text after the value (`"%"`, `" px"`).
    pub fn unit(mut self, u: impl Into<String>) -> Slider {
        self.unit = u.into();
        self.refresh_texts();
        self
    }
    /// Show the value next to the track (default on).
    pub fn show_value(mut self, show: bool) -> Slider {
        self.show_value = show;
        self
    }
    /// Ticks on the track at these values (chapters); values outside the
    /// range are dropped.
    pub fn marks(mut self, m: Vec<f64>) -> Slider {
        self.marks = clean_marks(m, self.min, self.max);
        self
    }
    /// Replace the marks; true if they changed.
    pub fn set_marks(&mut self, m: Vec<f64>) -> bool {
        let m = clean_marks(m, self.min, self.max);
        let changed = m != self.marks;
        self.marks = m;
        changed
    }
    pub fn value(&self) -> f64 {
        self.value
    }
    /// True if it changed.
    pub fn set_value(&mut self, v: f64) -> bool {
        let v = snap_to_step(v, self.min, self.max, self.step);
        let changed = v != self.value;
        self.value = v;
        if changed {
            self.refresh_texts();
        }
        changed
    }
    pub fn range(&self) -> (f64, f64) {
        (self.min, self.max)
    }

    fn refresh_texts(&mut self) {
        use std::fmt::Write;
        for (text, v) in self.texts.iter_mut().zip([self.value, self.min, self.max]) {
            text.clear();
            let _ = write!(text, "{v:.*}{}", self.decimals, self.unit);
        }
    }

    fn shown(&self) -> &str {
        self.texts.first().map_or("", String::as_str)
    }

    fn frac(&self) -> f64 {
        if self.max > self.min {
            (self.value - self.min) / (self.max - self.min)
        } else {
            0.0
        }
    }

    /// Track strip and thumb size in physical px for a widget box.
    fn geometry(&self, b: crate::Bounds, s: f32, m: &crate::Metrics) -> (PxRect, i32, i32) {
        let r = snap(b, s);
        let reserve = if self.show_value {
            px(self.label_w + m.md, s)
        } else {
            0
        };
        let track = PxRect::new(r.x0, r.y0, (r.x1 - reserve).max(r.x0), r.y1);
        let tw = px(m.sm, s).max(2 * px(m.bevel, s).max(1) + 2);
        let th = px(m.control_h * 0.6, s);
        (track, tw, th)
    }

    fn set_from_x(&mut self, cx: &mut Cx<'_>, x: f32, grab: i32) {
        let (track, tw, _) = self.geometry(cx.bounds, cx.scale, &cx.theme.metrics);
        let rel = px(x, cx.scale) - track.x0 - grab;
        let f = frac_at(rel, track.w(), tw);
        self.change(cx, self.min + f * (self.max - self.min));
    }

    /// Move to `v`; true if the value changed.
    fn change(&mut self, cx: &mut Cx<'_>, v: f64) -> bool {
        let v = snap_to_step(v, self.min, self.max, self.step);
        let changed = v != self.value;
        if changed {
            self.value = v;
            self.refresh_texts();
            cx.emit(Event::Changed(cx.id));
        }
        cx.repaint();
        changed
    }

    /// A one-shot adjustment (key, wheel): changed and finished at once.
    fn adjust(&mut self, cx: &mut Cx<'_>, v: f64) {
        if self.change(cx, v) {
            cx.emit(Event::Submitted(cx.id));
        }
    }
}

impl Widget for Slider {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        let st = cx.theme.text_style(&cx.theme.label);
        self.label_w = if self.show_value {
            self.texts
                .iter()
                .skip(1)
                .map(|t| cx.text.layout_cached(t, st, None, cx.scale).width().ceil())
                .fold(0.0, f32::max)
        } else {
            0.0
        };
        let extra = if self.show_value {
            self.label_w + m.md
        } else {
            0.0
        };
        Measured::from((m.control_h * 6.0 + extra, m.control_h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.checkbox);
        let thumb_look = cx.look(&cx.theme.button);
        let s = cx.scale;
        let m = cx.theme.metrics;
        let (track, tw, th) = self.geometry(cx.bounds, s, &m);
        let bw = cx.line(m.bevel);
        // The groove.
        let gh = px(m.xs, s).max(2 * bw + 1);
        let gy = track.y0 + (track.h() - gh) / 2;
        let groove = PxRect::new(track.x0, gy, track.x1, gy + gh);
        if let Some(bg) = look.bg {
            cx.painter.fill(groove, bg);
        }
        cx.painter
            .bevel(groove, bw, false, look.bevel_light, look.bevel_dark);
        // Marks: a tick through the groove at each value.
        if !self.marks.is_empty() {
            let (tick, reach) = (cx.line(m.border), px(m.xs, s));
            let span = self.max - self.min;
            for v in &self.marks {
                let f = if span > 0.0 {
                    (v - self.min) / span
                } else {
                    0.0
                };
                let x = track.x0 + thumb_pos(f, track.w(), tw) + (tw - tick) / 2;
                cx.painter.fill(
                    PxRect::new(x, groove.y0 - reach, x + tick, groove.y1 + reach),
                    look.fg,
                );
            }
        }
        // The thumb.
        let tx = track.x0 + thumb_pos(self.frac(), track.w(), tw);
        let ty = track.y0 + (track.h() - th) / 2;
        let thumb = PxRect::new(tx, ty, tx + tw, ty + th);
        let pressed = self.drag.is_some();
        let bg = if pressed {
            thumb_look.bg_pressed
        } else if cx.hovered {
            thumb_look.bg_hover
        } else {
            thumb_look.bg
        };
        if let Some(bg) = bg {
            cx.painter.fill(thumb, bg);
        }
        cx.painter.bevel(
            thumb,
            bw,
            !pressed,
            thumb_look.bevel_light,
            thumb_look.bevel_dark,
        );
        if cx.focused && cx.window_focused {
            cx.painter
                .frame(thumb.inset(bw), cx.line(m.border), look.focus);
        }
        if self.show_value {
            let l = cx
                .text
                .layout_cached(self.shown(), cx.theme.text_style(&look), None, s);
            let full = snap(cx.bounds, s);
            let w = crate::geom::px(l.width(), s);
            let (_, y) = text_origin(within(full, s), full, 0, &l, s);
            cx.painter
                .text(cx.text, &l, (full.x1 - w) as f32, y, look.fg);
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
                x,
                ..
            } => {
                let (track, tw, _) = self.geometry(cx.bounds, cx.scale, &cx.theme.metrics);
                let px_x = px(*x, cx.scale);
                let tx = track.x0 + thumb_pos(self.frac(), track.w(), tw);
                // Grabbing the thumb keeps the value until it moves; a click
                // on the groove jumps there.
                let on_thumb = px_x >= tx && px_x < tx + tw;
                let grab = if on_thumb { px_x - (tx + tw / 2) } else { 0 };
                self.drag = Some(grab);
                if !on_thumb {
                    self.set_from_x(cx, *x, 0);
                }
                cx.repaint();
                true
            }
            Input::PointerMove { x, .. } => {
                if let Some(g) = self.drag {
                    self.set_from_x(cx, *x, g);
                    return true;
                }
                false
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => {
                if self.drag.take().is_some() {
                    cx.emit(Event::Submitted(cx.id));
                }
                cx.repaint();
                true
            }
            Input::Scroll { dy, steps120_y, .. } => {
                let n = if *steps120_y != 0 {
                    f64::from(*steps120_y) / 120.0
                } else if *dy != 0.0 {
                    f64::from(dy.signum())
                } else {
                    return false;
                };
                self.adjust(cx, self.value - n * self.step);
                true
            }
            Input::Key(k) if !k.mods.ctrl && !k.mods.alt => {
                let v = match k.key {
                    Key::Left | Key::Down => self.value - self.step,
                    Key::Right | Key::Up => self.value + self.step,
                    Key::PageDown => self.value - self.page,
                    Key::PageUp => self.value + self.page,
                    Key::Home => self.min,
                    Key::End => self.max,
                    _ => return false,
                };
                self.adjust(cx, v);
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

    fn access(&self) -> Access {
        Access {
            role: Role::Slider,
            value: Some(self.shown().to_string()),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Number(self.value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_snap_to_the_step_grid_and_the_ends() {
        assert_eq!(snap_to_step(47.0, 0.0, 100.0, 5.0), 45.0);
        assert_eq!(snap_to_step(48.0, 0.0, 100.0, 5.0), 50.0);
        assert_eq!(snap_to_step(-3.0, 0.0, 100.0, 5.0), 0.0);
        assert_eq!(snap_to_step(250.0, 0.0, 100.0, 5.0), 100.0);
        // Grid is anchored at min, not at zero.
        assert_eq!(snap_to_step(11.0, 1.0, 100.0, 5.0), 11.0);
        // No float drift.
        assert_eq!(snap_to_step(0.3, 0.0, 1.0, 0.1), 0.3);
        // max stays reachable when the grid does not hit it.
        assert_eq!(snap_to_step(100.0, 0.0, 100.0, 30.0), 100.0);
        assert_eq!(snap_to_step(60.0, 0.0, 100.0, 30.0), 60.0);
    }

    #[test]
    fn marks_are_kept_inside_the_range_sorted_and_unique() {
        let s = Slider::new(0.0, 100.0, 0.0).marks(vec![50.0, f64::NAN, -1.0, 20.0, 50.0, 100.5]);
        assert_eq!(s.marks, [20.0, 50.0]);
        let mut s = s;
        assert!(!s.set_marks(vec![50.0, 20.0]));
        assert!(s.set_marks(vec![]));
    }

    #[test]
    fn thumb_and_pointer_maths_round_trip() {
        // 200 px track, 8 px thumb: 192 px of travel.
        assert_eq!(thumb_pos(0.0, 200, 8), 0);
        assert_eq!(thumb_pos(1.0, 200, 8), 192);
        assert_eq!(thumb_pos(0.5, 200, 8), 96);
        assert_eq!(thumb_pos(2.0, 200, 8), 192);
        // A centre at the middle of the thumb travel is 0.5.
        assert_eq!(frac_at(100, 200, 8), 0.5);
        assert_eq!(frac_at(0, 200, 8), 0.0);
        assert_eq!(frac_at(500, 200, 8), 1.0);
        for i in 0..=20 {
            let f = f64::from(i) / 20.0;
            let p = thumb_pos(f, 200, 8);
            assert!((frac_at(p + 4, 200, 8) - f).abs() < 1.0 / 192.0 + 1e-9);
        }
    }
}
