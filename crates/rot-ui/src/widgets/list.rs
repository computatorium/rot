use crate::widget::{Constraint, MeasureCx, Measured};
use rot_text::Align;

use super::Empty;
use super::faces::Faces;
use crate::geom::{Bounds, PxRect, device_step, px, snap};
use crate::scrollbar::{self, Part, Thumb};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListRow {
    pub text: String,
    pub detail: Option<String>,
    pub sub: Option<String>,

    pub icon: Option<String>,

    pub family: Option<String>,

    pub marks: Vec<std::ops::Range<usize>>,
}

impl ListRow {
    pub fn new(text: impl Into<String>) -> ListRow {
        ListRow {
            text: text.into(),
            detail: None,
            sub: None,
            icon: None,
            family: None,
            marks: Vec::new(),
        }
    }
    pub fn family(mut self, family: impl Into<String>) -> ListRow {
        self.family = Some(family.into());
        self
    }
    pub fn marks(mut self, marks: Vec<std::ops::Range<usize>>) -> ListRow {
        self.marks = marks;
        self
    }
    pub fn caption(mut self, s: impl Into<String>) -> ListRow {
        self.sub = Some(s.into());
        self
    }
    pub fn icon(mut self, name: impl Into<String>) -> ListRow {
        self.icon = Some(name.into());
        self
    }
    pub fn detail(mut self, d: impl Into<String>) -> ListRow {
        self.detail = Some(d.into());
        self
    }
}

pub struct List {
    rows: Vec<ListRow>,
    selected: Option<usize>,
    offset: f32,
    visible_rows: usize,
    activate_on_click: bool,
    focusable: bool,
    hover_row: Option<usize>,
    press_row: Option<usize>,
    row_h: f32,
    view_h: f32,
    top: f32,
    reveal: Option<usize>,

    detail_face: Faces<1>,

    bar: Option<(PxRect, Thumb)>,

    bar_grab: Option<i32>,
    empty: Option<Empty>,
}

const ROWS_PER_DETENT: f32 = 3.0;

impl List {
    pub fn new(rows: Vec<ListRow>) -> List {
        List {
            selected: if rows.is_empty() { None } else { Some(0) },
            rows,
            offset: 0.0,
            visible_rows: 8,
            activate_on_click: false,
            focusable: true,
            hover_row: None,
            press_row: None,
            row_h: 0.0,
            view_h: 0.0,
            top: 0.0,
            reveal: None,
            detail_face: Faces::default(),
            bar: None,
            bar_grab: None,
            empty: None,
        }
    }

    pub fn set_empty(&mut self, empty: Option<Empty>) -> bool {
        if self.empty == empty {
            return false;
        }
        self.empty = empty;
        true
    }

    pub fn visible_rows(mut self, n: usize) -> List {
        self.visible_rows = n.max(1);
        self
    }

    pub fn activate_on_click(mut self, yes: bool) -> List {
        self.activate_on_click = yes;
        self
    }

    pub fn focusable(mut self, yes: bool) -> List {
        self.focusable = yes;
        self
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn row(&self, i: usize) -> Option<&ListRow> {
        self.rows.get(i)
    }

    pub fn set_rows(&mut self, rows: Vec<ListRow>) -> bool {
        if rows == self.rows {
            return false;
        }
        self.selected = if rows.is_empty() { None } else { Some(0) };
        self.rows = rows;
        self.offset = 0.0;
        self.hover_row = None;
        true
    }

    pub fn value(&self) -> Option<usize> {
        self.selected
    }

    pub fn set_value(&mut self, i: Option<usize>) -> bool {
        let i = i.filter(|i| *i < self.rows.len());
        let changed = i != self.selected;
        self.selected = i;
        if let Some(i) = self.selected {
            self.ensure_visible(i);
        }
        changed
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len().saturating_sub(1);
        let n = self
            .selected
            .unwrap_or(0)
            .saturating_add_signed(delta)
            .min(last);
        self.set_value(Some(n));
    }

    fn height(&self, control_h: f32) -> f32 {
        if self.rows.iter().any(|r| r.sub.is_some()) {
            (control_h * 1.5).ceil()
        } else {
            control_h
        }
    }

    fn page(&self) -> isize {
        if self.row_h > 0.0 {
            ((self.view_h / self.row_h).floor() as isize - 1).max(1)
        } else {
            self.visible_rows as isize
        }
    }

    fn max_offset(&self) -> f32 {
        (self.rows.len() as f32 * self.row_h - self.view_h).max(0.0)
    }

    fn ensure_visible(&mut self, i: usize) {
        if self.row_h <= 0.0 || self.view_h <= 0.0 {
            self.reveal = Some(i);
            return;
        }
        self.reveal = None;
        let y0 = i as f32 * self.row_h;
        let y1 = y0 + self.row_h;
        if y0 < self.offset {
            self.offset = y0;
        } else if y1 > self.offset + self.view_h {
            self.offset = y1 - self.view_h;
        }
        self.offset = self.offset.clamp(0.0, self.max_offset());
    }

    pub fn index_at(&self, y: f32) -> Option<usize> {
        self.row_at(y)
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        if self.row_h <= 0.0 {
            return None;
        }
        let r = ((y - self.top + self.offset) / self.row_h).floor();
        (r >= 0.0 && (r as usize) < self.rows.len()).then_some(r as usize)
    }

    fn set_selected(&mut self, cx: &mut Cx<'_>, i: usize) {
        let (was, offset) = (self.selected, self.offset);
        if was != Some(i) {
            self.set_value(Some(i));
            cx.emit(Event::SelectionChanged(cx.id, i));
        }
        if self.offset == offset {
            self.repaint_rows(cx, [was, Some(i)]);
        } else {
            cx.repaint();
        }
    }

    fn repaint_rows(&self, cx: &mut Cx<'_>, rows: [Option<usize>; 2]) {
        for i in rows.into_iter().flatten() {
            let y0 = cx.bounds.y0 + i as f32 * self.row_h - self.offset;
            cx.repaint_rect(Bounds::new(cx.bounds.x0, y0, cx.bounds.x1, y0 + self.row_h));
        }
    }
}

impl Widget for List {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        self.row_h = device_step(self.height(cx.theme.metrics.control_h), cx.scale);
        Measured::from((
            cx.theme.metrics.control_h * 8.0,
            self.row_h * self.visible_rows as f32,
        ))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.list);
        let s = cx.scale;
        self.row_h = device_step(self.height(cx.theme.metrics.control_h), cx.scale);
        self.view_h = cx.bounds.h();
        self.top = cx.bounds.y0;
        if let Some(i) = self.reveal.take().filter(|i| *i < self.rows.len()) {
            self.ensure_visible(i);
        }
        self.offset = self.offset.clamp(0.0, self.max_offset());
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let sb = cx.look(&cx.theme.scrollbar);
        let total = self.rows.len() as f32 * self.row_h;
        let overflow = total > self.view_h + 0.5;
        let bar_l = if overflow && !sb.overlay {
            cx.theme.metrics.scrollbar
        } else {
            0.0
        };
        self.bar = None;
        if self.rows.is_empty() || self.row_h <= 0.0 {
            if let Some(e) = &self.empty {
                e.paint(cx, &look, cx.bounds);
            }
            return;
        }
        let first = (self.offset / self.row_h).floor() as usize;
        let last =
            (((self.offset + self.view_h) / self.row_h).ceil() as usize).min(self.rows.len());
        let clip = cx.painter.clip();
        let list_clip = clip.intersect(&cx.px);
        let pad = crate::geom::px(look.pad_x, s);
        let st = cx.theme.text_style(&look);
        self.detail_face
            .sync(st, |b, _| b.clone().with_align(Align::Start));
        let st_detail = self.detail_face.get(st, 0);
        let ring = cx.focused && cx.window_focused;
        for i in first..last {
            let y0 = cx.bounds.y0 + i as f32 * self.row_h - self.offset;
            let rb = Bounds::new(cx.bounds.x0, y0, cx.bounds.x1 - bar_l, y0 + self.row_h);
            let rp = snap(rb, s);
            if !rp.intersects(&list_clip) {
                continue;
            }
            cx.painter.set_clip(list_clip.intersect(&rp));
            let selected = self.selected == Some(i);
            let (bg, fg, muted) = if selected {
                let (bg, fg, muted) = look.selected(ring || !self.focusable);
                (Some(bg), fg, muted)
            } else if self.hover_row == Some(i) {
                (look.bg_hover, look.fg, look.muted)
            } else {
                (None, look.fg, look.muted)
            };
            if let Some(bg) = bg {
                cx.painter.fill(rp, bg);
            }
            let Some(row) = self.rows.get(i) else { break };
            let title = match &row.family {
                Some(f) => {
                    let mut face = st.clone();
                    face.families.insert(0, f.clone());
                    cx.text.layout_cached(&row.text, &face, None, s)
                }
                None => cx.text.layout_cached(&row.text, st, None, s),
            };
            let detail = row
                .detail
                .as_deref()
                .map(|d| cx.text.layout_cached(d, st_detail, None, s));
            let mut lead = pad;
            if let Some(name) = &row.icon {
                let sz = cx.theme.metrics.row_icon();
                let w = px(sz, s);
                let area = PxRect::new(rp.x0 + pad, rp.y0, rp.x0 + pad + w, rp.y1);
                cx.painter.set_clip(list_clip.intersect(&rp));
                super::paint_icon(cx, Some(name), None, sz, area, fg);
                lead += w + pad;
            }
            let sub = row
                .sub
                .as_deref()
                .map(|d| cx.text.layout_cached(d, st_detail, None, s));
            let mid = rp.y0 + rp.h() / 2;
            let upper = PxRect::new(rp.x0, rp.y0, rp.x1, mid);
            let lower = PxRect::new(rp.x0, mid, rp.x1, rp.y1);
            let (tx, ty) = if sub.is_some() {
                super::text_origin(upper, lead, &title)
            } else {
                super::text_origin(rp, lead, &title)
            };
            let mut text_clip = list_clip.intersect(&rp);
            if let Some(d) = &detail {
                let dw = (d.width() * s).ceil() as i32;
                let dx = rp.x1 - pad - dw;
                let (_, dy) = super::text_origin(rp, 0, d);
                cx.painter.text(cx.text, d, dx as f32, dy, muted);
                text_clip.x1 = text_clip.x1.min(dx - pad);
            }
            cx.painter.set_clip(text_clip);
            cx.painter.text(cx.text, &title, tx, ty, fg);
            if !selected {
                super::paint_marks(cx, &title, (tx, ty), &row.marks, &look);
            }
            if let Some(l) = &sub {
                let (sx, sy) = super::text_origin(lower, lead, l);
                cx.painter.text(cx.text, l, sx, sy, muted);
            }
            if ring && selected {
                cx.painter.set_clip(list_clip.intersect(&rp));
                let fw = cx.line(cx.theme.metrics.border);
                cx.painter.frame(rp.inset(fw), fw, fg);
            }
        }
        cx.painter.set_clip(clip);
        if ring {
            cx.painter.set_clip(list_clip);
            cx.painter
                .frame(cx.px, cx.line(cx.theme.metrics.border), look.focus);
            cx.painter.set_clip(clip);
        }
        if overflow {
            let w = px(cx.theme.metrics.scrollbar, s);
            let strip = PxRect::new(cx.px.x1 - w, cx.px.y0, cx.px.x1, cx.px.y1);
            let min = px(cx.theme.metrics.control_h / 2.0, s);
            if let Some(t) = scrollbar::thumb(strip.h(), self.view_h, total, self.offset, min) {
                cx.painter.set_clip(list_clip);
                scrollbar::paint(
                    cx.painter,
                    &sb,
                    cx.line(cx.theme.metrics.bevel),
                    strip,
                    scrollbar::vertical_rects(strip, t),
                    self.bar_grab.is_some(),
                );
                cx.painter.set_clip(clip);
                self.bar = Some((strip, t));
            }
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::Key(k) if !k.mods.ctrl && !k.mods.alt => {
                let target = match k.key {
                    Key::Up => self.selected.map_or(0, |s| s.saturating_sub(1)),
                    Key::Down => self.selected.map_or(0, |s| s + 1),
                    Key::PageUp => self
                        .selected
                        .map_or(0, |s| s.saturating_sub(self.page() as usize)),
                    Key::PageDown => self.selected.map_or(0, |s| s + self.page() as usize),
                    Key::Home => 0,
                    Key::End => self.rows.len().saturating_sub(1),
                    Key::Enter | Key::Space => {
                        if let Some(s) = self.selected {
                            cx.emit(Event::Activated(cx.id, s));
                            return true;
                        }
                        return false;
                    }
                    _ => return false,
                };
                if self.rows.is_empty() {
                    return false;
                }
                self.set_selected(cx, target.min(self.rows.len().saturating_sub(1)));
                true
            }
            Input::Scroll { dy, steps120_y, .. } => {
                let delta = if *steps120_y != 0 {
                    *steps120_y as f32 / 120.0 * ROWS_PER_DETENT * self.row_h
                } else {
                    *dy
                };
                let o = (self.offset + delta).clamp(0.0, self.max_offset());
                if o != self.offset {
                    self.offset = o;
                    cx.repaint();
                }
                true
            }
            Input::PointerMove { y, .. } if self.bar_grab.is_some() => {
                if let (Some(g), Some((strip, t))) = (self.bar_grab, self.bar) {
                    let at = px(*y, cx.scale) - strip.y0 - g;
                    let o = scrollbar::offset_at(strip.h(), t.len, at, self.max_offset());
                    if o != self.offset {
                        self.offset = o;
                        cx.repaint();
                    }
                }
                true
            }
            Input::PointerMove { y, .. } => {
                let r = self.row_at(*y);
                if r != self.hover_row {
                    let was = std::mem::replace(&mut self.hover_row, r);
                    self.repaint_rows(cx, [was, r]);
                }
                false
            }
            Input::PointerLeave => {
                let was = self.hover_row.take();
                self.repaint_rows(cx, [was, None]);
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if self
                .bar
                .is_some_and(|(strip, _)| px(*x, cx.scale) >= strip.x0) =>
            {
                if let Some((strip, t)) = self.bar {
                    let at = px(*y, cx.scale) - strip.y0;
                    match scrollbar::part(t, at) {
                        Part::Thumb => self.bar_grab = Some(at - t.pos),
                        p => {
                            self.offset = scrollbar::page_to(
                                self.offset,
                                self.view_h,
                                self.row_h,
                                self.max_offset(),
                                p,
                            );
                        }
                    }
                    cx.repaint();
                }
                self.press_row = None;
                true
            }
            Input::Press {
                button: BUTTON_LEFT,
                y,
                count,
                ..
            } => {
                self.press_row = self.row_at(*y);
                if let Some(r) = self.press_row {
                    self.set_selected(cx, r);
                    if *count == 2 && !self.activate_on_click {
                        cx.emit(Event::Activated(cx.id, r));
                    }
                }
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                y,
                inside,
                ..
            } => {
                if self.bar_grab.take().is_some() {
                    cx.repaint();
                    return true;
                }
                if let Some(r) = self.row_at(*y)
                    && self.activate_on_click
                    && *inside
                    && Some(r) == self.press_row
                {
                    cx.emit(Event::Activated(cx.id, r));
                }
                self.press_row = None;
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
        self.focusable
    }

    fn access(&self) -> Access {
        let mut items = Vec::new();
        if self.row_h > 0.0 && !self.rows.is_empty() {
            let first = (self.offset / self.row_h).floor() as usize;
            let last =
                (((self.offset + self.view_h) / self.row_h).ceil() as usize).min(self.rows.len());
            for (i, row) in self.rows.iter().enumerate().take(last).skip(first) {
                let y0 = self.top + i as f32 * self.row_h - self.offset;
                items.push((
                    row.text.clone(),
                    self.selected == Some(i),
                    Bounds::new(0.0, y0, 0.0, y0 + self.row_h),
                ));
            }
        }
        Access {
            role: Role::List,
            items,
            ..Access::default()
        }
    }
}
