use super::*;

pub(super) fn separator_h(sm: f32) -> f32 {
    sm
}

#[derive(Clone, Copy, Default)]
pub(super) struct RowGeom {
    y0: f32,
    h: f32,
}

pub(super) type RowText = (TextLayout, Option<TextLayout>);

pub struct MenuPanel {
    menu: Menu,
    nav: MenuNav,
    rows: Vec<RowGeom>,
    text: Vec<RowText>,
    text_scale: f32,
    mnemonics: Vec<Option<(usize, char)>>,

    child: Option<usize>,
    check: crate::widgets::Glyph,
    arrow: crate::widgets::Glyph,
}

impl MenuPanel {
    pub fn new(menu: Menu, nested: bool, bar: bool) -> MenuPanel {
        let nav = MenuNav::new(&menu, nested, bar);
        let mnemonics = menu
            .items
            .iter()
            .map(|i| split_mnemonic(&i.label).1)
            .collect();
        MenuPanel {
            menu,
            nav,
            rows: Vec::new(),
            text: Vec::new(),
            text_scale: 0.0,
            mnemonics,
            child: None,
            check: crate::widgets::Glyph::default(),
            arrow: crate::widgets::Glyph::default(),
        }
    }

    pub fn select_first(mut self) -> MenuPanel {
        self.nav.select_first();
        self
    }

    pub fn selected(&self) -> Option<usize> {
        self.nav.sel
    }

    pub(super) fn ensure_text(
        &mut self,
        cx_text: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        scale: f32,
    ) {
        if self.text_scale == scale && self.text.len() == self.menu.items.len() {
            return;
        }
        let look = &theme.menu;
        let st = theme.text_style(look);
        self.text = self
            .menu
            .items
            .iter()
            .map(|i| {
                let (t, _) = split_mnemonic(&i.label);
                (
                    cx_text.layout(&t, st, None, scale),
                    i.accel.as_ref().map(|a| cx_text.layout(a, st, None, scale)),
                )
            })
            .collect();
        self.text_scale = scale;
    }

    pub(super) fn row_at(&self, y: f32, top: f32) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| y >= top + r.y0 && y < top + r.y0 + r.h)
    }

    pub(super) fn row_bounds(&self, i: usize, b: Bounds) -> Bounds {
        let r = self.rows.get(i).copied().unwrap_or_default();
        Bounds::new(b.x0, b.y0 + r.y0, b.x1, b.y0 + r.y0 + r.h)
    }

    pub(super) fn selectable(&self, i: usize) -> bool {
        self.menu.items.get(i).is_some_and(MenuItem::selectable)
    }

    pub(super) fn is_submenu(&self, i: usize) -> bool {
        self.menu
            .items
            .get(i)
            .is_some_and(|it| matches!(it.kind, ItemKind::Submenu(_)))
    }

    pub(super) fn open_sub(&mut self, cx: &mut Cx<'_>, i: usize) {
        let sub = match self.menu.items.get(i).map(|it| &it.kind) {
            Some(ItemKind::Submenu(m)) => m.with_accels(cx.shortcuts),
            _ => return,
        };
        if self.child == Some(i) {
            return;
        }
        let anchor = self.row_bounds(i, cx.bounds);
        self.child = Some(i);
        cx.open_popup(PopupSpec::beside(
            anchor,
            WidgetPopup::boxed(MenuPanel::new(sub, true, false).select_first()),
        ));
    }

    pub(super) fn close_sub(&mut self, cx: &mut Cx<'_>) {
        if self.child.take().is_some() {
            cx.close_child_popups();
        }
    }

    pub(super) fn apply(&mut self, cx: &mut Cx<'_>, out: NavOut) {
        match out {
            NavOut::None => {}
            NavOut::Moved => {
                if self.child.is_some() && self.child != self.nav.sel {
                    self.close_sub(cx);
                }
                cx.repaint();
            }
            NavOut::OpenSub(i) => {
                self.open_sub(cx, i);
                cx.repaint();
            }
            NavOut::Activate(i) => cx.finish_popup(PopupResult::Chosen(vec![i])),
            NavOut::Close => cx.finish_popup(PopupResult::Dismissed),
            NavOut::Navigate(d) => cx.finish_popup(PopupResult::Navigate(d)),
        }
    }
}

impl Widget for MenuPanel {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        self.ensure_text(cx.text, cx.theme, cx.scale);
        let m = cx.theme.metrics;
        let look = cx.look(&cx.theme.menu);
        let mut y = m.border;
        self.rows.clear();
        for it in &self.menu.items {
            let h = if it.kind == ItemKind::Separator {
                separator_h(m.sm)
            } else {
                m.control_h
            };
            self.rows.push(RowGeom { y0: y, h });
            y += h;
        }
        let label_w = self.text.iter().map(|t| t.0.width()).fold(0.0, f32::max);
        let accel_w = self
            .text
            .iter()
            .filter_map(|t| t.1.as_ref())
            .map(TextLayout::width)
            .fold(0.0, f32::max);
        let has_sub = self
            .menu
            .items
            .iter()
            .any(|i| matches!(i.kind, ItemKind::Submenu(_)));
        let ind = m.mark;
        let mut w = 2.0 * m.border + 2.0 * look.pad_x + ind + m.xs + label_w;
        if accel_w > 0.0 {
            w += m.lg + accel_w;
        }
        if has_sub {
            w += m.sm + ind / 2.0;
        }
        Measured::from((w.ceil(), (y + m.border).ceil()))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.menu);
        let m = cx.theme.metrics;
        let s = cx.scale;
        self.ensure_text(cx.text, cx.theme, s);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let bw = cx.line(m.border);
        cx.painter.frame(cx.px, bw, look.border);
        let inner = cx.px.inset(bw);
        let pad = px(look.pad_x, s);
        let ind = px(m.mark, s);
        let gap = px(m.xs, s);
        let arrow_w = px(m.mark / 2.0, s);
        let clip = cx.painter.clip();
        let rows = self
            .menu
            .items
            .iter()
            .zip(&self.rows)
            .zip(&self.text)
            .zip(&self.mnemonics)
            .enumerate();
        for (i, (((it, geom), text), mnemonic)) in rows {
            let rb = Bounds::new(
                cx.bounds.x0,
                cx.bounds.y0 + geom.y0,
                cx.bounds.x1,
                cx.bounds.y0 + geom.y0 + geom.h,
            );
            let r = snap(rb, s);
            let rp = PxRect::new(inner.x0, r.y0, inner.x1, r.y1);
            if !rp.intersects(&clip) {
                continue;
            }
            if it.kind == ItemKind::Separator {
                let y = rp.y0 + rp.h() / 2;
                cx.painter.fill(
                    PxRect::new(rp.x0 + pad, y, rp.x1 - pad, y + bw),
                    look.border,
                );
                continue;
            }
            let selected = self.nav.sel == Some(i);
            let (fg, muted) = if selected {
                (look.selection_text, look.selection_text)
            } else {
                (look.fg, look.muted)
            };
            let fg = if it.enabled { fg } else { look.muted };
            if selected {
                cx.painter.fill(rp, look.selection);
            }

            let ibox = PxRect::new(
                rp.x0 + pad,
                rp.y0 + (rp.h() - ind) / 2,
                rp.x0 + pad + ind,
                rp.y0 + (rp.h() - ind) / 2 + ind,
            );
            match it.kind {
                ItemKind::Check if it.checked => {
                    let sw = crate::widgets::tick_stroke(cx);
                    self.check
                        .draw(cx.painter, ibox, fg, Some(sw), crate::widgets::check_mark);
                }
                ItemKind::Radio(_) if it.checked => {
                    let q = ibox.w() / 3;
                    cx.painter.fill(
                        PxRect::new(ibox.x0 + q, ibox.y0 + q, ibox.x1 - q, ibox.y1 - q),
                        fg,
                    );
                }
                _ => {}
            }

            let (lt, at) = text;
            let lx = rp.x0 + pad + ind + gap;
            let (tx, ty) = text_origin(within(rp, s), rp, lx - rp.x0, lt, s);
            cx.painter.text(cx.text, lt, tx, ty, fg);
            if let Some((idx, mc)) = *mnemonic {
                let a = lt.caret(idx);
                let b = lt.caret(idx + mc.len_utf8());
                let (x0, x1) = (
                    crate::widgets::at_px(tx, a.x, s),
                    crate::widgets::at_px(tx, b.x, s),
                );
                let ul = cx.line(cx.theme.metrics.border);
                let uy = crate::widgets::at_px(ty, lt.first_baseline(), s) + ul;
                cx.painter
                    .fill(PxRect::new(x0, uy, x1.max(x0 + 1), uy + ul), fg);
            }

            let right = if matches!(it.kind, ItemKind::Submenu(_)) {
                rp.x1 - pad - arrow_w - px(m.sm, s)
            } else {
                rp.x1 - pad
            };
            if let Some(at) = at {
                let aw = crate::geom::px(at.width(), s);
                let (_, ay) = text_origin(within(rp, s), rp, 0, at, s);
                let c = if it.enabled { muted } else { look.muted };
                cx.painter.text(cx.text, at, (right - aw) as f32, ay, c);
            }
            if matches!(it.kind, ItemKind::Submenu(_)) {
                let ah = arrow_w * 2;
                let area = PxRect::new(
                    rp.x1 - pad - arrow_w,
                    rp.y0 + (rp.h() - ah) / 2,
                    rp.x1 - pad,
                    rp.y0 + (rp.h() - ah) / 2 + ah,
                );
                self.arrow.draw(cx.painter, area, fg, None, |w, h| {
                    let mut pb = tiny_skia::PathBuilder::new();
                    pb.move_to(0.0, h * 0.2);
                    pb.line_to(w, h * 0.5);
                    pb.line_to(0.0, h * 0.8);
                    pb.close();
                    pb.finish()
                });
            }
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::Key(k) => {
                if let Some(nk) = nav_key(k) {
                    let out = self.nav.key(nk);
                    self.apply(cx, out);
                }

                true
            }
            Input::PointerMove { y, .. } => {
                let row = self.row_at(*y, cx.bounds.y0);
                let sel = row.filter(|r| self.selectable(*r));
                if sel != self.nav.sel {
                    self.nav.sel = sel;
                    if self.child.is_some() && self.child != sel {
                        self.close_sub(cx);
                    }
                    if let Some(i) = sel
                        && self.is_submenu(i)
                    {
                        self.open_sub(cx, i);
                    }
                    cx.repaint();
                }
                true
            }
            Input::PointerLeave => {
                if self.child.is_none() && self.nav.sel.is_some() {
                    self.nav.sel = None;
                    cx.repaint();
                }
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                y,
                ..
            } => {
                if let Some(i) = self.row_at(*y, cx.bounds.y0)
                    && self.selectable(i)
                    && self.is_submenu(i)
                {
                    self.open_sub(cx, i);
                    self.nav.sel = Some(i);
                    cx.repaint();
                }
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                y,
                inside: true,
                ..
            } => {
                if let Some(i) = self.row_at(*y, cx.bounds.y0)
                    && self.selectable(i)
                    && !self.is_submenu(i)
                {
                    cx.finish_popup(PopupResult::Chosen(vec![i]));
                }
                true
            }
            Input::Popup(r) => {
                match (r, self.nav.sel) {
                    (PopupResult::Chosen(p), Some(i)) => {
                        let mut path = vec![i];
                        path.extend(p);
                        cx.finish_popup(PopupResult::Chosen(path));
                    }
                    (PopupResult::Navigate(d), _) => cx.finish_popup(PopupResult::Navigate(*d)),
                    _ => {
                        self.child = None;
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

    fn invalidate(&mut self) {
        self.text.clear();
        self.text_scale = 0.0;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Menu,
            items: self
                .menu
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| i.kind != ItemKind::Separator)
                .map(|(n, i)| {
                    (
                        split_mnemonic(&i.label).0,
                        self.nav.sel == Some(n),
                        Bounds::default(),
                    )
                })
                .collect(),
            ..Access::default()
        }
    }
}
