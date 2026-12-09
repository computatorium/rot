//! Colour choosers: [`ColorPicker`] (saturation/value square, hue strip,
//! alpha strip, hex field and R G B (A) number fields) and [`ColorButton`]
//! (a swatch that opens a picker).
//!
//! The pure part is [`ColorModel`] (hue is kept apart from the RGB value,
//! so dragging through grey does not lose it) and [`PickerGeometry`]
//! (where the parts are). Everything but the sampled colours of the
//! picture itself comes from the theme; colour spaces are
//! `rot_theme::Rgba`'s (S8).

use crate::widget::{Constraint, MeasureCx, Measured};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rot_theme::{Hsv, Rgba};

use crate::geom::{Bounds, PxRect, snap};
use crate::image::Image;
use crate::layout::Layout;
use crate::popup::{KeyAction, PopupContent, PopupResult, PopupSpec};
use crate::ui::Ui;
use crate::widget::{
    Access, BUTTON_LEFT, CursorShape, Cx, Event, ImeState, Input, Key, KeyPress, PaintCx, Role,
    Widget,
};

use super::{SpinBox, TextInput, control_frame};

// ---------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------

/// The colour being edited: hue, saturation and value as the user dragged
/// them (so a grey keeps its hue), and alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorModel {
    hsv: Hsv,
    alpha: u8,
}

impl ColorModel {
    pub fn new(c: Rgba) -> ColorModel {
        ColorModel {
            hsv: c.to_hsv(),
            alpha: c.a,
        }
    }

    pub fn rgba(&self) -> Rgba {
        Rgba::from_hsv(self.hsv).with_alpha(self.alpha)
    }

    pub fn hue(&self) -> f64 {
        self.hsv.h
    }

    pub fn saturation(&self) -> f64 {
        self.hsv.s
    }

    pub fn value(&self) -> f64 {
        self.hsv.v
    }

    pub fn alpha(&self) -> u8 {
        self.alpha
    }

    /// Take a colour from outside (a number field, the hex text): the hue
    /// is kept where the colour has none (grey, black). True if the colour
    /// changed.
    pub fn set_rgba(&mut self, c: Rgba) -> bool {
        if c == self.rgba() {
            return false;
        }
        let n = c.to_hsv();
        let hue = if n.s == 0.0 || n.v == 0.0 {
            self.hsv.h
        } else {
            n.h
        };
        self.hsv = Hsv {
            h: hue,
            s: if n.v == 0.0 { self.hsv.s } else { n.s },
            v: n.v,
        };
        self.alpha = c.a;
        true
    }

    /// Saturation and value from the square (each 0..1).
    pub fn set_sv(&mut self, s: f64, v: f64) -> bool {
        let n = Hsv {
            h: self.hsv.h,
            s: s.clamp(0.0, 1.0),
            v: v.clamp(0.0, 1.0),
        };
        let changed = n != self.hsv;
        self.hsv = n;
        changed
    }

    /// Hue in degrees (wrapped into 0..360).
    pub fn set_hue(&mut self, h: f64) -> bool {
        let h = if h.is_finite() {
            h.rem_euclid(360.0)
        } else {
            0.0
        };
        let changed = h != self.hsv.h;
        self.hsv.h = h;
        changed
    }

    pub fn set_alpha(&mut self, a: u8) -> bool {
        let changed = a != self.alpha;
        self.alpha = a;
        changed
    }
}

/// A position along `[from, to]` as 0..1 (clamped); 0 for an empty range.
pub fn fraction_at(p: f32, from: f32, to: f32) -> f64 {
    if to <= from {
        return 0.0;
    }
    f64::from(((p - from) / (to - from)).clamp(0.0, 1.0))
}

// ---------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------

/// A part of the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Plane,
    Hue,
    Alpha,
    Hex,
    Red,
    Green,
    Blue,
    Opacity,
}

impl Part {
    fn is_text(self) -> bool {
        !matches!(self, Part::Plane | Part::Hue | Part::Alpha)
    }

    fn tip(self) -> &'static str {
        match self {
            Part::Plane => "Saturation and value",
            Part::Hue => "Hue",
            Part::Alpha => "Opacity",
            Part::Hex => "Colour as hex, rgb(), hsl() or oklch()",
            Part::Red => "Red",
            Part::Green => "Green",
            Part::Blue => "Blue",
            Part::Opacity => "Opacity (0 to 255)",
        }
    }
}

/// Where the parts are, logical window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickerGeometry {
    pub plane: Bounds,
    pub hue: Bounds,
    /// Zero-sized without alpha.
    pub alpha: Bounds,
    pub hex: Bounds,
    pub swatch: Bounds,
    pub channels: [Bounds; 4],
    pub with_alpha: bool,
    pub size: (f32, f32),
}

impl PickerGeometry {
    /// Lay the picker out from the top-left of `at`.
    pub fn new(at: Bounds, m: &crate::theme::Metrics, with_alpha: bool) -> PickerGeometry {
        let (h, gap) = (m.control_h, m.sm);
        let side = h * 8.0;
        let strip = m.chip_h;
        let w = side + gap + strip;
        let (x0, mut y) = (at.x0, at.y0);
        let plane = Bounds::new(x0, y, x0 + side, y + side);
        let hue = Bounds::new(x0 + side + gap, y, x0 + w, y + side);
        y += side + gap;
        let alpha = if with_alpha {
            let a = Bounds::new(x0, y, x0 + w, y + strip);
            y += strip + gap;
            a
        } else {
            Bounds::new(x0, y, x0, y)
        };
        let swatch_w = m.swatch_w;
        let hex = Bounds::new(x0, y, x0 + w - swatch_w - gap, y + h);
        let swatch = Bounds::new(x0 + w - swatch_w, y, x0 + w, y + h);
        y += h + gap;
        let n = if with_alpha { 4.0 } else { 3.0 };
        let cw = ((w - (n - 1.0) * gap) / n).floor();
        let mut channels = [Bounds::new(x0, y, x0, y); 4];
        for (i, c) in channels.iter_mut().enumerate() {
            let cx0 = x0 + (cw + gap) * i as f32;
            *c = Bounds::new(cx0, y, cx0 + cw, y + h);
        }
        PickerGeometry {
            plane,
            hue,
            alpha,
            hex,
            swatch,
            channels,
            with_alpha,
            size: (w, y + h - at.y0),
        }
    }

    pub fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        let n = if self.with_alpha { 4 } else { 3 };
        let chan = [Part::Red, Part::Green, Part::Blue, Part::Opacity];
        if self.plane.contains(x, y) {
            Some(Part::Plane)
        } else if self.hue.contains(x, y) {
            Some(Part::Hue)
        } else if self.with_alpha && self.alpha.contains(x, y) {
            Some(Part::Alpha)
        } else if self.hex.contains(x, y) {
            Some(Part::Hex)
        } else {
            self.channels
                .iter()
                .zip(chan)
                .take(n)
                .find(|(b, _)| b.contains(x, y))
                .map(|(_, p)| p)
        }
    }

    pub fn bounds_of(&self, p: Part) -> Bounds {
        match p {
            Part::Plane => self.plane,
            Part::Hue => self.hue,
            Part::Alpha => self.alpha,
            Part::Hex => self.hex,
            Part::Red => self.channels[0],
            Part::Green => self.channels[1],
            Part::Blue => self.channels[2],
            Part::Opacity => self.channels[3],
        }
    }
}

// ---------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------

/// Checkerboard under translucent colours: squares of `cell` physical px
/// in the two sunken/raised surface colours of the theme.
pub(crate) fn paint_checker(cx: &mut PaintCx<'_, '_>, r: PxRect, cell: i32) {
    let c = &cx.theme.tokens.colors;
    let (a, b) = (c.sunken, c.raised);
    let cell = cell.max(1);
    let clip = cx.painter.clip();
    cx.painter.set_clip(clip.intersect(&r));
    let mut y = r.y0;
    let mut row = 0;
    while y < r.y1 {
        let mut x = r.x0;
        let mut col = row;
        while x < r.x1 {
            let sq = PxRect::new(x, y, (x + cell).min(r.x1), (y + cell).min(r.y1));
            cx.painter.fill(sq, if col % 2 == 0 { a } else { b });
            x += cell;
            col += 1;
        }
        y += cell;
        row += 1;
    }
    cx.painter.set_clip(clip);
}

/// A colour (translucent ones over the checkerboard) in a framed box.
pub(crate) fn paint_swatch(cx: &mut PaintCx<'_, '_>, r: PxRect, c: Rgba) {
    let look = cx.look(&cx.theme.input);
    let lw = cx.line(1.0);
    let inner = r.inset(lw);
    if c.a < 255 {
        let cell = cx.line(cx.theme.metrics.xs * 2.0);
        paint_checker(cx, inner, cell);
    }
    cx.painter.fill(inner, c);
    cx.painter.frame(r, lw, look.border);
}

/// Cached pictures of the three gradients, rebuilt only when their size or
/// source colour changes.
#[derive(Default)]
struct Pictures {
    plane: Option<((i32, i32, u32), Image)>,
    hue: Option<((i32, i32), Image)>,
    alpha: Option<((i32, i32, u32), Image)>,
}

/// The saturation/value square for `hue`: saturation grows to the right,
/// value to the top.
pub fn plane_pixels(w: i32, h: i32, hue: f64) -> Vec<u8> {
    let (w, h) = (w.max(1) as usize, h.max(1) as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let v = 1.0 - y as f64 / (h - 1).max(1) as f64;
        for x in 0..w {
            let s = x as f64 / (w - 1).max(1) as f64;
            let c = Rgba::from_hsv(Hsv { h: hue, s, v });
            out.extend_from_slice(&[c.r, c.g, c.b, 255]);
        }
    }
    out
}

/// The hue strip: 0° at the top to 360° at the bottom.
pub fn hue_pixels(w: i32, h: i32) -> Vec<u8> {
    let (w, h) = (w.max(1) as usize, h.max(1) as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let c = Rgba::from_hsv(Hsv {
            h: 360.0 * y as f64 / h as f64,
            s: 1.0,
            v: 1.0,
        });
        for _ in 0..w {
            out.extend_from_slice(&[c.r, c.g, c.b, 255]);
        }
    }
    out
}

/// The alpha strip: `c` from transparent at the left to opaque at the right.
pub fn alpha_pixels(w: i32, h: i32, c: Rgba) -> Vec<u8> {
    let (w, h) = (w.max(1) as usize, h.max(1) as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for _ in 0..h {
        for x in 0..w {
            let a = crate::geom::px(255.0 * x as f64 / (w - 1).max(1) as f64, 1.0) as u8;
            out.extend_from_slice(&[c.r, c.g, c.b, a]);
        }
    }
    out
}

impl Pictures {
    fn plane(&mut self, w: i32, h: i32, hue: f64) -> Option<&Image> {
        let key = (w, h, crate::geom::px(hue * 4.0, 1.0) as u32);
        if self.plane.as_ref().is_none_or(|(k, _)| *k != key) {
            let img = Image::from_rgba(
                w as u32,
                h as u32,
                plane_pixels(w, h, f64::from(key.2) / 4.0),
            )
            .ok()?;
            self.plane = Some((key, img));
        }
        self.plane.as_ref().map(|(_, i)| i)
    }

    fn hue(&mut self, w: i32, h: i32) -> Option<&Image> {
        let key = (w, h);
        if self.hue.as_ref().is_none_or(|(k, _)| *k != key) {
            let img = Image::from_rgba(w as u32, h as u32, hue_pixels(w, h)).ok()?;
            self.hue = Some((key, img));
        }
        self.hue.as_ref().map(|(_, i)| i)
    }

    fn alpha(&mut self, w: i32, h: i32, c: Rgba) -> Option<&Image> {
        let key = (w, h, u32::from_be_bytes([0, c.r, c.g, c.b]));
        if self.alpha.as_ref().is_none_or(|(k, _)| *k != key) {
            let img = Image::from_rgba(w as u32, h as u32, alpha_pixels(w, h, c)).ok()?;
            self.alpha = Some((key, img));
        }
        self.alpha.as_ref().map(|(_, i)| i)
    }
}

// ---------------------------------------------------------------------
// ColorPicker
// ---------------------------------------------------------------------

const PARTS: [Part; 8] = [
    Part::Plane,
    Part::Hue,
    Part::Alpha,
    Part::Hex,
    Part::Red,
    Part::Green,
    Part::Blue,
    Part::Opacity,
];

/// A full colour chooser. Drag in the square (saturation across, value up)
/// and along the hue and alpha strips, or type in the hex field (hex, or
/// anything `Rgba::parse_css` reads) and the R G B (A) fields. On the
/// square and strips the arrow keys move by 1 % (hue: 1°), with Shift by
/// 10 %; Tab moves between the parts. Emits [`Event::Changed`] while the
/// colour changes (also while dragging) and [`Event::Submitted`] when a
/// drag ends, a key adjusted a part or Enter ended a field.
pub struct ColorPicker {
    model: ColorModel,
    with_alpha: bool,
    focus: Part,
    drag: Option<Part>,
    pressed: Option<Part>,
    hex: TextInput,
    channels: [SpinBox; 4],
    hex_typing: bool,
    pictures: Pictures,
    over: Option<Part>,
    last: Option<PickerGeometry>,
}

fn channel_box(v: u8) -> SpinBox {
    SpinBox::new(0.0, 255.0, f64::from(v))
}

impl ColorPicker {
    pub fn new(c: Rgba) -> ColorPicker {
        let mut p = ColorPicker {
            model: ColorModel::new(c.with_alpha(255)),
            with_alpha: false,
            focus: Part::Plane,
            drag: None,
            pressed: None,
            hex: TextInput::new(),
            channels: [
                channel_box(0),
                channel_box(0),
                channel_box(0),
                channel_box(255),
            ],
            hex_typing: false,
            pictures: Pictures::default(),
            over: None,
            last: None,
        };
        p.model = ColorModel::new(c);
        p.model.set_alpha(255);
        p.sync_fields();
        p
    }

    /// Edit the alpha too (a strip and an A field); off, the colour is
    /// always opaque.
    pub fn alpha(mut self, on: bool) -> ColorPicker {
        self.with_alpha = on;
        self
    }

    pub fn value(&self) -> Rgba {
        let c = self.model.rgba();
        if self.with_alpha {
            c
        } else {
            c.with_alpha(255)
        }
    }

    pub fn model(&self) -> &ColorModel {
        &self.model
    }

    /// True if the colour changed.
    pub fn set_value(&mut self, c: Rgba) -> bool {
        let c = if self.with_alpha {
            c
        } else {
            c.with_alpha(255)
        };
        let changed = self.model.set_rgba(c);
        if changed {
            self.hex_typing = false;
            self.sync_fields();
        }
        changed
    }

    /// Bring the text fields in line with the colour (the one being typed
    /// into keeps its text).
    fn sync_fields(&mut self) {
        let c = self.value();
        if !self.hex_typing {
            self.hex.set_value(c.hex());
        }
        for (b, v) in self.channels.iter_mut().zip([c.r, c.g, c.b, c.a]) {
            b.set_value(f64::from(v));
        }
    }

    fn parts(&self) -> Vec<Part> {
        PARTS
            .iter()
            .copied()
            .filter(|p| self.with_alpha || !matches!(p, Part::Alpha | Part::Opacity))
            .collect()
    }

    fn geometry(&self, b: Bounds, cx_metrics: &crate::theme::Metrics) -> PickerGeometry {
        PickerGeometry::new(b, cx_metrics, self.with_alpha)
    }

    /// Hand the focus to `p`: the old text part is told it lost it.
    fn focus_part(&mut self, cx: &mut Cx<'_>, g: &PickerGeometry, p: Part) {
        if self.focus == p {
            return;
        }
        let old = self.focus;
        self.send(cx, g, old, &Input::FocusOut);
        self.focus = p;
        self.send(cx, g, p, &Input::FocusIn);
        cx.repaint();
    }

    /// Give input to a text part and act on what it reports.
    fn send(&mut self, cx: &mut Cx<'_>, g: &PickerGeometry, p: Part, ev: &Input) -> bool {
        if !p.is_text() {
            return false;
        }
        let focused = self.focus == p && cx.focused;
        let b = g.bounds_of(p);
        let (used, events) = match p {
            Part::Hex => cx.part(b, focused, false, |c| self.hex.input(c, ev)),
            _ => {
                let Some(channel) = self.channels.get_mut(p_index(p)) else {
                    return false;
                };
                cx.part(b, focused, false, |c| channel.input(c, ev))
            }
        };
        for e in events {
            self.part_event(cx, p, e);
        }
        used
    }

    fn part_event(&mut self, cx: &mut Cx<'_>, p: Part, e: Event) {
        match (p, e) {
            (Part::Hex, Event::Changed(_)) => {
                let typed = self.hex.value().trim().to_owned();
                if let Ok(mut c) = Rgba::parse_css(&typed) {
                    // `#rrggbb` leaves the opacity alone.
                    let bare = typed.starts_with('#') && matches!(typed.len(), 4 | 7);
                    if bare || !self.with_alpha {
                        c.a = if self.with_alpha {
                            self.model.alpha()
                        } else {
                            255
                        };
                    }
                    self.hex_typing = true;
                    if self.model.set_rgba(c) {
                        cx.emit(Event::Changed(cx.id));
                    }
                    self.sync_fields();
                    cx.repaint();
                }
            }
            (Part::Hex, Event::Submitted(_)) => {
                self.hex_typing = false;
                self.sync_fields();
                cx.emit(Event::Submitted(cx.id));
                cx.repaint();
            }
            (_, Event::Changed(_)) => {
                let v = |i: usize| {
                    self.channels
                        .get(i)
                        .map_or(0, |c| crate::geom::px(c.value(), 1.0).clamp(0, 255) as u8)
                };
                let c = Rgba {
                    r: v(0),
                    g: v(1),
                    b: v(2),
                    a: if self.with_alpha { v(3) } else { 255 },
                };
                if self.model.set_rgba(c) {
                    self.hex_typing = false;
                    self.sync_fields();
                    cx.emit(Event::Changed(cx.id));
                }
                cx.repaint();
            }
            (_, Event::Submitted(_)) => cx.emit(Event::Submitted(cx.id)),
            _ => {}
        }
    }

    /// Apply a pointer position to the part being dragged.
    fn drag_to(&mut self, cx: &mut Cx<'_>, g: &PickerGeometry, p: Part, x: f32, y: f32) {
        let changed = match p {
            Part::Plane => {
                let s = fraction_at(x, g.plane.x0, g.plane.x1);
                let v = 1.0 - fraction_at(y, g.plane.y0, g.plane.y1);
                self.model.set_sv(s, v)
            }
            Part::Hue => {
                // 360° would be 0° again: the strip ends just short of it.
                let h = fraction_at(y, g.hue.y0, g.hue.y1) * 360.0;
                self.model.set_hue(if h >= 360.0 { 359.999 } else { h })
            }
            Part::Alpha => {
                let a = crate::geom::px(fraction_at(x, g.alpha.x0, g.alpha.x1) * 255.0, 1.0) as u8;
                self.model.set_alpha(a)
            }
            _ => false,
        };
        self.changed(cx, changed);
    }

    fn changed(&mut self, cx: &mut Cx<'_>, did: bool) {
        if did {
            self.hex_typing = false;
            self.sync_fields();
            cx.emit(Event::Changed(cx.id));
            cx.repaint();
        }
    }

    /// Arrow keys on the square and the strips.
    fn adjust(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        let step = if k.mods.shift { 0.10 } else { 0.01 };
        let sign = |neg: Key, pos: Key| {
            if k.key == neg {
                Some(-1.0)
            } else if k.key == pos {
                Some(1.0)
            } else {
                None
            }
        };
        let changed = match self.focus {
            Part::Plane => {
                let (s, v) = (self.model.saturation(), self.model.value());
                if let Some(d) = sign(Key::Left, Key::Right) {
                    self.model.set_sv(s + d * step, v)
                } else if let Some(d) = sign(Key::Down, Key::Up) {
                    self.model.set_sv(s, v + d * step)
                } else {
                    return false;
                }
            }
            Part::Hue => {
                let deg = if k.mods.shift { 10.0 } else { 1.0 };
                let d = sign(Key::Left, Key::Right).or_else(|| sign(Key::Down, Key::Up));
                match d {
                    Some(d) => self.model.set_hue(self.model.hue() + d * deg),
                    None => return false,
                }
            }
            Part::Alpha => {
                let d = sign(Key::Left, Key::Right).or_else(|| sign(Key::Down, Key::Up));
                match d {
                    Some(d) => {
                        let a =
                            crate::geom::px(f64::from(self.model.alpha()) + d * step * 255.0, 1.0)
                                as f32;
                        self.model.set_alpha(a.clamp(0.0, 255.0) as u8)
                    }
                    None => return false,
                }
            }
            _ => return false,
        };
        self.changed(cx, changed);
        // A key press is a whole adjustment.
        cx.emit(Event::Submitted(cx.id));
        true
    }
}

fn p_index(p: Part) -> usize {
    match p {
        Part::Red => 0,
        Part::Green => 1,
        Part::Blue => 2,
        _ => 3,
    }
}

impl Widget for ColorPicker {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        Measured::from(
            self.geometry(Bounds::from_size(0.0, 0.0), &cx.theme.metrics)
                .size,
        )
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let m = cx.theme.metrics;
        let s = cx.scale;
        let g = self.geometry(cx.bounds, &m);
        self.last = Some(g);
        let lw = cx.line(1.0);
        let colors = cx.theme.tokens.colors.clone();
        let look = cx.look(&cx.theme.input);
        let c = self.value();
        let ring = |cx: &mut PaintCx<'_, '_>, r: PxRect, part: Part, me: &ColorPicker| {
            let on = cx.focused && cx.window_focused && me.focus == part;
            cx.painter
                .frame(r, lw, if on { look.focus } else { look.border });
            if on {
                cx.painter.frame(r.inset(lw), lw, look.focus);
            }
        };

        // Saturation/value square.
        let pr = snap(g.plane, s);
        let inner = pr.inset(lw);
        if let Some(img) = self.pictures.plane(inner.w(), inner.h(), self.model.hue()) {
            cx.painter.image(img, inner, None);
        }
        ring(cx, pr, Part::Plane, self);
        let mx =
            inner.x0 + crate::geom::px(self.model.saturation() * f64::from(inner.w() - 1), 1.0);
        let my =
            inner.y0 + crate::geom::px((1.0 - self.model.value()) * f64::from(inner.h() - 1), 1.0);
        let half = (cx.line(m.xs) * 2).max(3);
        let cross = PxRect::new(mx - half, my - half, mx + half + 1, my + half + 1);
        let mark = Rgba::from_hsv(Hsv {
            h: self.model.hue(),
            s: self.model.saturation(),
            v: self.model.value(),
        })
        .extreme_against();
        let clip = cx.painter.clip();
        cx.painter.set_clip(clip.intersect(&inner));
        cx.painter.frame(cross, lw, mark);
        cx.painter.set_clip(clip);

        // Hue strip.
        let hr = snap(g.hue, s);
        let hi = hr.inset(lw);
        if let Some(img) = self.pictures.hue(hi.w(), hi.h()) {
            cx.painter.image(img, hi, None);
        }
        ring(cx, hr, Part::Hue, self);
        let hy = hi.y0 + crate::geom::px(self.model.hue() / 360.0 * f64::from(hi.h() - 1), 1.0);
        let bar = PxRect::new(hi.x0, hy - lw, hi.x1, hy + 2 * lw);
        cx.painter.set_clip(clip.intersect(&hi));
        cx.painter.frame(bar, lw, colors.text);
        cx.painter.frame(bar.inset(lw), lw, colors.background);
        cx.painter.set_clip(clip);

        // Alpha strip over the checkerboard.
        if self.with_alpha {
            let ar = snap(g.alpha, s);
            let ai = ar.inset(lw);
            paint_checker(cx, ai, cx.line(m.xs * 2.0));
            let opaque = c.with_alpha(255);
            if let Some(img) = self.pictures.alpha(ai.w(), ai.h(), opaque) {
                cx.painter.image(img, ai, None);
            }
            ring(cx, ar, Part::Alpha, self);
            let ax = ai.x0 + crate::geom::px(f64::from(c.a) / 255.0 * f64::from(ai.w() - 1), 1.0);
            let bar = PxRect::new(ax - lw, ai.y0, ax + 2 * lw, ai.y1);
            cx.painter.set_clip(clip.intersect(&ai));
            cx.painter.frame(bar, lw, colors.text);
            cx.painter.frame(bar.inset(lw), lw, colors.background);
            cx.painter.set_clip(clip);
        }

        // Fields and the preview swatch.
        let f = cx.focused && self.focus == Part::Hex;
        cx.part(g.hex, f, false, |p| self.hex.paint(p));
        paint_swatch(cx, snap(g.swatch, s), c);
        let n = if self.with_alpha { 4 } else { 3 };
        let parts = [Part::Red, Part::Green, Part::Blue, Part::Opacity];
        let fields = parts.into_iter().zip(self.channels.iter_mut());
        for ((part, channel), b) in fields.zip(g.channels).take(n) {
            let f = cx.focused && self.focus == part;
            cx.part(b, f, false, |p| channel.paint(p));
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let g = self.geometry(cx.bounds, &cx.theme.metrics);
        match ev {
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                cx.request_focus();
                let Some(p) = g.part_at(*x, *y) else {
                    return true;
                };
                self.focus_part(cx, &g, p);
                if p.is_text() {
                    self.pressed = Some(p);
                    self.send(cx, &g, p, ev);
                } else {
                    self.drag = Some(p);
                    self.drag_to(cx, &g, p, *x, *y);
                }
                cx.repaint();
                true
            }
            Input::PointerMove { x, y } => {
                if let Some(p) = self.drag {
                    self.drag_to(cx, &g, p, *x, *y);
                    return true;
                }
                if let Some(p) = self.pressed {
                    return self.send(cx, &g, p, ev);
                }
                let over = g.part_at(*x, *y);
                if over != self.over {
                    self.over = over;
                }
                false
            }
            Input::PointerLeave => {
                self.over = None;
                false
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => {
                if self.drag.take().is_some() {
                    cx.emit(Event::Submitted(cx.id));
                    cx.repaint();
                }
                if let Some(p) = self.pressed.take() {
                    self.send(cx, &g, p, ev);
                }
                true
            }
            Input::Key(k) => {
                let plain = !k.mods.ctrl && !k.mods.alt && !k.mods.logo;
                if k.key == Key::Tab && plain {
                    let parts = self.parts();
                    let i = parts.iter().position(|p| *p == self.focus).unwrap_or(0);
                    let next = if k.mods.shift {
                        i.checked_sub(1)
                    } else {
                        Some(i + 1).filter(|n| *n < parts.len())
                    };
                    return match next.and_then(|n| parts.get(n).copied()) {
                        Some(p) => {
                            self.focus_part(cx, &g, p);
                            true
                        }
                        None => false,
                    };
                }
                if self.focus.is_text() {
                    return self.send(cx, &g, self.focus, ev);
                }
                plain && self.adjust(cx, k)
            }
            Input::FocusIn => {
                let p = self.focus;
                self.send(cx, &g, p, ev);
                cx.repaint();
                false
            }
            Input::FocusOut => {
                let p = self.focus;
                self.send(cx, &g, p, ev);
                self.focus = Part::Plane;
                self.drag = None;
                self.pressed = None;
                cx.repaint();
                false
            }
            Input::Paste(_)
            | Input::PasteData { .. }
            | Input::Preedit { .. }
            | Input::Commit(_)
            | Input::DeleteSurrounding { .. } => {
                let p = self.focus;
                self.send(cx, &g, p, ev)
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn press_feedback(&self) -> bool {
        false
    }

    fn cursor(&self) -> CursorShape {
        match self.over {
            Some(p) if p.is_text() => CursorShape::Text,
            _ => CursorShape::Default,
        }
    }

    fn invalidate(&mut self) {
        self.hex.invalidate();
        for c in &mut self.channels {
            c.invalidate();
        }
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Group,
            label: Some("Colour".into()),
            value: Some(self.value().hex()),
            ..Access::default()
        }
    }

    fn ime(&self) -> Option<ImeState> {
        (self.focus == Part::Hex).then(|| self.hex.ime()).flatten()
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Text(self.value().hex()))
    }

    fn tooltip(&self) -> Option<(String, Bounds)> {
        let (p, g) = (self.over?, self.last?);
        Some((p.tip().to_owned(), g.bounds_of(p)))
    }
}

// ---------------------------------------------------------------------
// ColorButton
// ---------------------------------------------------------------------

/// What the pop-up of a [`ColorButton`] reports back.
#[derive(Clone, Copy)]
struct Chosen {
    color: Rgba,
    cancelled: bool,
}

struct ColorPopup {
    start: Rgba,
    alpha: bool,
    out: Rc<Cell<Chosen>>,
    picker: Option<crate::Id<ColorPicker>>,
}

impl PopupContent for ColorPopup {
    fn build(&mut self, ui: &mut Ui) {
        let root = ui.root();
        let id = ui.add(
            root,
            ColorPicker::new(self.start).alpha(self.alpha),
            Layout::default().grow(1.0),
        );
        ui.set_focus(Some(id.id()));
        self.picker = Some(id);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) -> Option<PopupResult> {
        if let Event::Changed(w) = e
            && let Some(p) = self.picker
            && w == p
            && let Some(picker) = ui.get(p)
        {
            let mut o = self.out.get();
            o.color = picker.value();
            self.out.set(o);
        }
        None
    }

    fn key(&mut self, _ui: &mut Ui, k: &KeyPress) -> KeyAction {
        if k.key == Key::Escape {
            let mut o = self.out.get();
            o.cancelled = true;
            self.out.set(o);
            return KeyAction::Close(PopupResult::Dismissed);
        }
        KeyAction::Pass
    }
}

/// A button showing a colour; it opens a [`ColorPicker`]. The new colour
/// applies when the pop-up closes (an outside click or Enter keeps it,
/// Esc restores the old one). Emits [`Event::Changed`].
pub struct ColorButton {
    value: Rgba,
    with_alpha: bool,
    open: Option<Rc<Cell<Chosen>>>,
    dismissed: Option<Instant>,
}

/// A click right after the pop-up went away is the click that dismissed it.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

impl ColorButton {
    pub fn new(c: Rgba) -> ColorButton {
        ColorButton {
            value: c,
            with_alpha: false,
            open: None,
            dismissed: None,
        }
    }

    pub fn alpha(mut self, on: bool) -> ColorButton {
        self.with_alpha = on;
        if !on {
            self.value.a = 255;
        }
        self
    }

    pub fn value(&self) -> Rgba {
        self.value
    }

    /// True if it changed.
    pub fn set_value(&mut self, c: Rgba) -> bool {
        let c = if self.with_alpha {
            c
        } else {
            c.with_alpha(255)
        };
        let changed = c != self.value;
        self.value = c;
        changed
    }

    fn open(&mut self, cx: &mut Cx<'_>) {
        let out = Rc::new(Cell::new(Chosen {
            color: self.value,
            cancelled: false,
        }));
        self.open = Some(out.clone());
        let content = ColorPopup {
            start: self.value,
            alpha: self.with_alpha,
            out,
            picker: None,
        };
        cx.open_popup(PopupSpec::below(cx.bounds, Box::new(content)));
        cx.repaint();
    }
}

impl Widget for ColorButton {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let h = cx.theme.metrics.control_h;
        Measured::from((h * 2.2, h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.button);
        let open = self.open.is_some();
        let bg = if open {
            look.bg_pressed
        } else if cx.hovered {
            look.bg_hover
        } else {
            look.bg
        };
        if let Some(bg) = bg {
            cx.painter.fill(cx.px, bg);
        }
        let inner = control_frame(cx, &look, cx.px, open);
        let pad = crate::geom::px(cx.theme.metrics.xs, cx.scale).max(1);
        paint_swatch(cx, inner.inset(pad), self.value);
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
                if self.open.is_none() && !again {
                    self.open(cx);
                }
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => true,
            Input::Popup(_) => {
                if let Some(out) = self.open.take() {
                    let o = out.get();
                    if !o.cancelled && self.set_value(o.color) {
                        cx.emit(Event::Changed(cx.id));
                    }
                }
                self.dismissed = Some(Instant::now());
                cx.repaint();
                true
            }
            Input::Key(k) if !k.mods.ctrl && !k.mods.shift => {
                let open_key = matches!(k.key, Key::Enter | Key::Space | Key::F(4))
                    || (k.key == Key::Down && k.mods.alt);
                if open_key {
                    if self.open.is_none() {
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
            role: Role::Button,
            label: Some("Colour".into()),
            value: Some(self.value.hex()),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Text(self.value.hex()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(h: &str) -> Rgba {
        Rgba::parse(h).unwrap()
    }

    #[test]
    fn dragging_through_grey_keeps_the_hue() {
        let mut m = ColorModel::new(rgb("#3366cc"));
        let hue = m.hue();
        assert!((hue - 220.0).abs() < 0.01, "{hue}");
        assert!(m.set_sv(0.0, 0.5));
        assert_eq!(m.rgba(), Rgba::rgb(128, 128, 128));
        assert_eq!(
            m.hue(),
            hue,
            "grey has no hue of its own, the model keeps it"
        );
        assert!(m.set_sv(1.0, 1.0));
        assert_eq!(
            m.rgba(),
            Rgba::from_hsv(Hsv {
                h: hue,
                s: 1.0,
                v: 1.0
            })
        );
        // Black: value 0 loses saturation too, both are kept.
        assert!(m.set_sv(1.0, 0.0));
        assert_eq!(m.rgba(), Rgba::BLACK);
        assert_eq!((m.hue(), m.saturation()), (hue, 1.0));
    }

    #[test]
    fn colours_from_outside_keep_hue_and_report_changes() {
        let mut m = ColorModel::new(rgb("#ff0000"));
        m.set_hue(120.0);
        // The same colour (what a number field echoes) changes nothing.
        let c = m.rgba();
        assert!(!m.set_rgba(c));
        // A grey keeps the hue the picker had.
        assert!(m.set_rgba(Rgba::rgb(80, 80, 80)));
        assert_eq!(m.hue(), 120.0);
        // A real colour takes its own.
        assert!(m.set_rgba(rgb("#0000ff")));
        assert!((m.hue() - 240.0).abs() < 1e-9);
        assert!(m.set_rgba(rgb("#0000ff").with_alpha(10)));
        assert_eq!(m.alpha(), 10);
        assert!(!m.set_alpha(10));
        assert!(m.set_alpha(11));
    }

    #[test]
    fn model_inputs_are_clamped() {
        let mut m = ColorModel::new(Rgba::WHITE);
        assert!(m.set_sv(-3.0, 9.0) || m.saturation() == 0.0);
        assert_eq!((m.saturation(), m.value()), (0.0, 1.0));
        assert!(m.set_hue(-90.0));
        assert_eq!(m.hue(), 270.0);
        m.set_hue(f64::NAN);
        assert_eq!(m.hue(), 0.0);
        assert_eq!(fraction_at(5.0, 10.0, 110.0), 0.0);
        assert_eq!(fraction_at(60.0, 10.0, 110.0), 0.5);
        assert_eq!(fraction_at(500.0, 10.0, 110.0), 1.0);
        assert_eq!(fraction_at(5.0, 10.0, 10.0), 0.0);
    }

    #[test]
    fn gradient_pictures_hit_their_corners() {
        // Square: white top-left, hue at top-right, black along the bottom.
        let (w, h) = (11, 11);
        let px = plane_pixels(w, h, 0.0);
        let at = |x: i32, y: i32| {
            let i = ((y * w + x) * 4) as usize;
            Rgba::rgb(px[i], px[i + 1], px[i + 2])
        };
        assert_eq!(at(0, 0), Rgba::WHITE);
        assert_eq!(at(w - 1, 0), Rgba::rgb(255, 0, 0));
        assert_eq!(at(0, h - 1), Rgba::BLACK);
        assert_eq!(at(w - 1, h - 1), Rgba::BLACK);
        assert_eq!(px.len(), (w * h * 4) as usize);
        // Hue strip: red at the top, cyan half way.
        let hp = hue_pixels(2, 360);
        assert_eq!(&hp[..4], &[255, 0, 0, 255]);
        let mid = (180 * 2 * 4) as usize;
        assert_eq!(&hp[mid..mid + 4], &[0, 255, 255, 255]);
        // Alpha strip: transparent to opaque, the colour itself.
        let ap = alpha_pixels(5, 1, rgb("#102030"));
        assert_eq!(&ap[..4], &[0x10, 0x20, 0x30, 0]);
        assert_eq!(&ap[16..20], &[0x10, 0x20, 0x30, 255]);
        assert_eq!(ap[11], 128, "the middle");
        // Degenerate sizes do not panic.
        assert_eq!(plane_pixels(0, 0, 10.0).len(), 4);
        assert_eq!(alpha_pixels(1, 1, Rgba::WHITE).len(), 4);
    }

    fn metrics() -> crate::theme::Metrics {
        crate::theme::Metrics::from_tokens(&crate::theme::builtin_tokens())
    }

    #[test]
    fn the_picker_lays_its_parts_out_without_overlap() {
        let m = metrics();
        for alpha in [false, true] {
            let at = Bounds::new(10.0, 20.0, 400.0, 500.0);
            let g = PickerGeometry::new(at, &m, alpha);
            assert_eq!(g.plane.w(), g.plane.h(), "the square is square");
            assert_eq!(g.hue.h(), g.plane.h());
            assert_eq!((g.plane.x0, g.plane.y0), (10.0, 20.0));
            let boxes: Vec<Bounds> = std::iter::once(g.plane)
                .chain([g.hue, g.hex, g.swatch])
                .chain(alpha.then_some(g.alpha))
                .chain(g.channels.iter().take(if alpha { 4 } else { 3 }).copied())
                .collect();
            for (i, a) in boxes.iter().enumerate() {
                for b in &boxes[i + 1..] {
                    let overlap = a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
                    assert!(!overlap, "{a:?} {b:?}");
                }
                assert!(a.x1 <= 10.0 + g.size.0 + 0.01 && a.y1 <= 20.0 + g.size.1 + 0.01);
            }
            // Every part answers to its own centre.
            for p in PARTS {
                if matches!(p, Part::Alpha | Part::Opacity) && !alpha {
                    continue;
                }
                let b = g.bounds_of(p);
                assert_eq!(g.part_at((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0), Some(p));
            }
            assert_eq!(g.part_at(-1.0, 0.0), None);
        }
        let with = PickerGeometry::new(Bounds::from_size(0.0, 0.0), &m, true);
        let without = PickerGeometry::new(Bounds::from_size(0.0, 0.0), &m, false);
        assert!(with.size.1 > without.size.1);
        assert_eq!(with.size.0, without.size.0);
    }

    #[test]
    fn typed_text_updates_the_colour_and_keeps_alpha_for_bare_hex() {
        let mut p = ColorPicker::new(rgb("#112233")).alpha(true);
        assert!(p.set_value(rgb("#11223380")));
        assert_eq!(p.value().a, 0x80);
        assert_eq!(p.hex.value(), "#11223380");
        assert_eq!(p.channels[3].value(), 128.0);
        // Opaque-only pickers drop alpha.
        let mut q = ColorPicker::new(rgb("#11223380"));
        assert_eq!(q.value().a, 255);
        assert!(!q.set_value(rgb("#112233")));
        assert!(q.set_value(rgb("#445566").with_alpha(7)));
        assert_eq!(q.value(), rgb("#445566"));
        assert_eq!(q.hex.value(), "#445566");
        assert_eq!(q.channels[0].value(), 68.0);
        assert_eq!(q.parts().len(), 6);
        assert_eq!(p.parts().len(), 8);
    }

    #[test]
    fn the_button_holds_an_opaque_colour_unless_alpha_is_wanted() {
        let mut b = ColorButton::new(rgb("#11223380"));
        assert_eq!(b.value().a, 0x80);
        b = b.alpha(false);
        assert_eq!(b.value().a, 255);
        assert!(!b.set_value(rgb("#112233")));
        assert!(b.set_value(rgb("#445566").with_alpha(3)));
        assert_eq!(b.value(), rgb("#445566"));
        let mut t = ColorButton::new(Rgba::WHITE).alpha(true);
        assert!(t.set_value(rgb("#00000040")));
        assert_eq!(t.value().a, 0x40);
    }
}
