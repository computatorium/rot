use super::*;

pub(super) const PARTS: [Part; 8] = [
    Part::Plane,
    Part::Hue,
    Part::Alpha,
    Part::Hex,
    Part::Red,
    Part::Green,
    Part::Blue,
    Part::Opacity,
];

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

pub(super) fn channel_box(v: u8) -> SpinBox {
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

    pub(super) fn sync_fields(&mut self) {
        let c = self.value();
        if !self.hex_typing {
            self.hex.set_value(c.hex());
        }
        for (b, v) in self.channels.iter_mut().zip([c.r, c.g, c.b, c.a]) {
            b.set_value(f64::from(v));
        }
    }

    pub(super) fn parts(&self) -> Vec<Part> {
        PARTS
            .iter()
            .copied()
            .filter(|p| self.with_alpha || !matches!(p, Part::Alpha | Part::Opacity))
            .collect()
    }

    pub(super) fn geometry(&self, b: Bounds, cx_metrics: &crate::theme::Metrics) -> PickerGeometry {
        PickerGeometry::new(b, cx_metrics, self.with_alpha)
    }

    pub(super) fn focus_part(&mut self, cx: &mut Cx<'_>, g: &PickerGeometry, p: Part) {
        if self.focus == p {
            return;
        }
        let old = self.focus;
        self.send(cx, g, old, &Input::FocusOut);
        self.focus = p;
        self.send(cx, g, p, &Input::FocusIn);
        cx.repaint();
    }

    pub(super) fn send(
        &mut self,
        cx: &mut Cx<'_>,
        g: &PickerGeometry,
        p: Part,
        ev: &Input,
    ) -> bool {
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

    pub(super) fn part_event(&mut self, cx: &mut Cx<'_>, p: Part, e: Event) {
        match (p, e) {
            (Part::Hex, Event::Changed(_)) => {
                let typed = self.hex.value().trim().to_owned();
                if let Ok(mut c) = Rgba::parse_css(&typed) {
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

    pub(super) fn drag_to(&mut self, cx: &mut Cx<'_>, g: &PickerGeometry, p: Part, x: f32, y: f32) {
        let changed = match p {
            Part::Plane => {
                let s = fraction_at(x, g.plane.x0, g.plane.x1);
                let v = 1.0 - fraction_at(y, g.plane.y0, g.plane.y1);
                self.model.set_sv(s, v)
            }
            Part::Hue => {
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

    pub(super) fn changed(&mut self, cx: &mut Cx<'_>, did: bool) {
        if did {
            self.hex_typing = false;
            self.sync_fields();
            cx.emit(Event::Changed(cx.id));
            cx.repaint();
        }
    }

    pub(super) fn adjust(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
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

        cx.emit(Event::Submitted(cx.id));
        true
    }
}

pub(super) fn p_index(p: Part) -> usize {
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
