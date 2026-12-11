use super::*;

pub(super) fn aligned_x(rect: PxRect, pad: i32, width_px: i32, align: Align) -> i32 {
    match align {
        Align::Start => rect.x0 + pad,
        Align::End => rect.x1 - pad - width_px,
        Align::Center => rect.x0 + (rect.w() - width_px) / 2,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tri {
    Up,
    Down,
    Right,
}

#[derive(Default)]
pub(super) struct Triangles {
    paths: Vec<(Tri, i32, i32, tiny_skia::Path)>,
}

impl Triangles {
    const KEEP: usize = 8;

    fn draw(&mut self, p: &mut crate::Painter<'_>, area: PxRect, dir: Tri, c: Rgba) {
        let (w, h) = (area.w(), area.h());
        let at = match self
            .paths
            .iter()
            .position(|e| e.0 == dir && e.1 == w && e.2 == h)
        {
            Some(at) => at,
            None => {
                let Some(path) = triangle_path(dir, w as f32, h as f32) else {
                    return;
                };
                if self.paths.len() >= Self::KEEP {
                    self.paths.clear();
                }
                self.paths.push((dir, w, h, path));
                self.paths.len() - 1
            }
        };
        if let Some(e) = self.paths.get(at) {
            p.path(area, &e.3, c, None);
        }
    }
}

pub(super) fn triangle_path(dir: Tri, w: f32, h: f32) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    match dir {
        Tri::Up => {
            pb.move_to(0.0, h);
            pb.line_to(w, h);
            pb.line_to(w / 2.0, 0.0);
        }
        Tri::Down => {
            pb.move_to(0.0, 0.0);
            pb.line_to(w, 0.0);
            pb.line_to(w / 2.0, h);
        }
        Tri::Right => {
            pb.move_to(0.0, 0.0);
            pb.line_to(w, h / 2.0);
            pb.line_to(0.0, h);
        }
    }
    pb.close();
    pb.finish()
}

pub(super) fn edge_frame(
    p: &mut crate::Painter<'_>,
    look: &crate::Look,
    r: PxRect,
    bw: i32,
    pressed: bool,
) {
    match look.edge {
        Edge::Flat => {}
        Edge::Border => p.frame(r, bw, look.border),
        Edge::Raised => p.bevel(r, bw, !pressed, look.bevel_light, look.bevel_dark),
        Edge::Sunken => p.bevel(r, bw, false, look.bevel_light, look.bevel_dark),
    }
}

pub(super) fn face_index(numeric: bool, bold: bool) -> usize {
    usize::from(numeric) | usize::from(bold) << 1
}

pub(super) fn tri_px(row_h: f32, scale: f32) -> i32 {
    px(row_h * 0.3, scale).max(3) | 1
}

impl<M: TableModel> Table<M> {
    pub(super) fn paint_table(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.list);
        let sb = cx.look(&cx.theme.scrollbar);
        let mut hlook = cx.theme.header.clone();
        if let Some(o) = &self.header_override {
            o.apply(&mut hlook);
        }
        let s = cx.scale;
        self.sync(cx.bounds, cx.theme, cx.scale, sb.overlay);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let clip = cx.painter.clip();
        let area = clip.intersect(&cx.px);
        let body_px = snap(self.geo.body, s).intersect(&area);
        let pad = px(look.pad_x, s);
        let bw = cx.line(cx.theme.metrics.bevel);
        let win = self.window();
        let body_x0 = self.geo.body.x0;
        let st = cx.theme.text_style(&look);
        self.faces.sync(st, |b, i| {
            let mut t = b.clone();
            t.tabular_numerals = i & 1 != 0;
            if i & 2 != 0 {
                t.weight = 700.0;
            }
            t
        });
        let tree = self.model.is_tree();
        let first_col = self.first_visible_col();
        let ring = cx.focused && cx.window_focused;
        let cursor = self.cursor_row();
        let step = self.indent();
        let gst = cx.theme.text_style(&hlook);
        for d in win {
            let (top, bot) = (self.row_edge(d), self.row_edge(d + 1));
            let rp = snap(Bounds::new(self.geo.body.x0, top, self.geo.body.x1, bot), s);
            let vis = rp.intersect(&body_px);
            if vis.is_empty() {
                continue;
            }
            cx.painter.set_clip(vis);
            let i = match self.slot(d) {
                Slot::Row(r) => r,
                Slot::Head(k) => {
                    if let Some(bg) = hlook.bg {
                        cx.painter.fill(rp, bg);
                    }
                    let label = self.heads.get(k).map_or("", |h| h.1.as_str());
                    let ly = cx.text.layout_elided(
                        label,
                        gst,
                        self.geo.body.w() - 2.0 * hlook.pad_x,
                        s,
                        rot_text::Elide::End,
                    );
                    let (_, y) = text_origin(within(rp, s), rp, 0, &ly, s);
                    cx.painter.text(
                        cx.text,
                        &ly,
                        (rp.x0 + px(hlook.pad_x, s)) as f32,
                        y,
                        hlook.fg,
                    );
                    continue;
                }
            };
            let selected = self.sel.contains(self.model.key(i));
            let (bg, fg, muted) = if selected {
                (
                    Some(look.selection),
                    look.selection_text,
                    look.selection_text,
                )
            } else if self.hover_row == Some(i) {
                (look.bg_hover, look.fg, look.muted)
            } else if i % 2 == 1 && look.stripe.is_some() {
                (look.stripe, look.fg, look.muted)
            } else {
                (None, look.fg, look.muted)
            };
            if let Some(bg) = bg {
                cx.painter.fill(rp, bg);
            }
            for (ci, col, x0, x1) in spans(&self.columns, &self.order, body_x0 - self.offset_x) {
                let cb = snap(Bounds::new(x0, top, x1, bot), s);
                let cell_px = PxRect::new(cb.x0, rp.y0, cb.x1, rp.y1);
                let cell_clip = vis.intersect(&cell_px);
                if cell_clip.is_empty() {
                    continue;
                }
                let lead_col = tree && Some(ci) == first_col;
                let mut indent = if lead_col {
                    (self.model.depth(i) as f32 + 1.0) * step
                } else {
                    0.0
                };
                cx.painter.set_clip(cell_clip);

                if Some(ci) == first_col {
                    let thumb = self.model.thumbnail(i);
                    let name = self.model.icon(i);
                    if thumb.is_some() || name.is_some() {
                        let sz = cx.theme.metrics.row_icon();
                        let ix = cell_px.x0 + pad + px(indent, s);
                        let area = PxRect::new(ix, rp.y0, ix + px(sz, s), rp.y1);
                        crate::widgets::paint_icon(
                            cx,
                            name.as_deref(),
                            thumb.as_ref(),
                            sz,
                            area,
                            None,
                        );
                        indent += sz + look.pad_x;
                    }
                }
                if lead_col && let Some(open) = self.model.expanded(i) {
                    let sz = tri_px(self.row_h, s);
                    let dx = cell_px.x0
                        + pad
                        + px(self.model.depth(i) as f32 * step, s)
                        + (px(step, s) - sz) / 2;
                    let dy = rp.y0 + (rp.h() - sz) / 2;
                    self.triangles.draw(
                        cx.painter,
                        PxRect::new(dx, dy, dx + sz, dy + sz),
                        if open { Tri::Down } else { Tri::Right },
                        fg,
                    );
                }
                let avail = ((x1 - x0) - 2.0 * look.pad_x - indent).max(0.0);
                let cell = self.model.cell(i, ci);
                let face = self.faces.get(st, face_index(col.numeric, cell.bold));
                let layout =
                    cx.text
                        .layout_elided(&cell.text, face, avail, s, rot_text::Elide::End);
                let wpx = (layout.width() * s).ceil() as i32;
                let mut inner = cell_px;
                inner.x0 += px(indent, s);
                let x = aligned_x(inner, pad, wpx, col.align);
                let (_, y) = text_origin(within(rp, s), rp, 0, &layout, s);
                let c = match (selected, cell.tone) {
                    (true, _) | (false, Tone::Normal) => fg,
                    (false, Tone::Muted) => muted,
                    (false, t) => cx.theme.tone(&look, t),
                };
                cx.painter.text(cx.text, &layout, x as f32, y, c);
                if !selected {
                    crate::widgets::paint_marks(cx, &layout, (x as f32, y), &cell.marks, &look);
                }
            }
            cx.painter.set_clip(vis);
            if self.drop_key == Some(self.model.key(i)) {
                cx.painter.frame(rp, bw * 2, look.focus);
            }
            if ring && cursor == Some(i) {
                cx.painter
                    .frame(rp, cx.line(cx.theme.metrics.border), look.focus);
            }
        }

        let head_px = snap(self.geo.header, s);
        let hvis = head_px.intersect(&area);
        if !hvis.is_empty() {
            cx.painter.set_clip(hvis);
            if let Some(bg) = hlook.bg {
                cx.painter.fill(head_px, bg);
            }
            let hst = cx.theme.text_style(&hlook);
            let max_x = snap(self.geo.body, s).x1;
            let tri = tri_px(self.row_h, s);
            let hpad = px(hlook.pad_x, s);
            for (ci, col, x0, x1) in spans(&self.columns, &self.order, body_x0 - self.offset_x) {
                let cb = snap(
                    Bounds::new(x0, self.geo.header.y0, x1, self.geo.header.y1),
                    s,
                );
                let cell_clip = hvis.intersect(&PxRect::new(cb.x0, cb.y0, cb.x1.min(max_x), cb.y1));
                if cell_clip.is_empty() {
                    continue;
                }
                cx.painter.set_clip(cell_clip);
                let pressed = self.press_head == Some(ci) && self.grab.is_none();
                let hover = self.hover_head == Some(ci) && self.grab.is_none();
                let bg = if pressed {
                    hlook.bg_pressed
                } else if hover {
                    hlook.bg_hover
                } else {
                    hlook.bg
                };
                if let Some(bg) = bg {
                    cx.painter.fill(cb, bg);
                }
                edge_frame(cx.painter, &hlook, cb, bw, pressed);
                let sorted = self.sort.filter(|(c, _)| *c == ci).map(|(_, d)| d);
                let reserve = if sorted.is_some() { tri + hpad } else { 0 };
                let avail = (x1 - x0 - 2.0 * hlook.pad_x - reserve as f32 / s).max(0.0);
                let ly = cx
                    .text
                    .layout_elided(&col.title, hst, avail, s, rot_text::Elide::End);
                let wpx = (ly.width() * s).ceil() as i32;
                let text_box = PxRect::new(cb.x0, cb.y0, cb.x1 - reserve, cb.y1);
                let x = aligned_x(text_box, hpad, wpx, col.align);
                let (_, y) = text_origin(within(cb, s), cb, 0, &ly, s);
                cx.painter.text(cx.text, &ly, x as f32, y, hlook.fg);
                if let Some(d) = sorted {
                    let tx = cb.x1 - hpad - tri;
                    let ty = cb.y0 + (cb.h() - tri) / 2;
                    self.triangles.draw(
                        cx.painter,
                        PxRect::new(tx, ty, tx + tri, ty + tri),
                        if d == SortDir::Asc {
                            Tri::Up
                        } else {
                            Tri::Down
                        },
                        hlook.fg,
                    );
                }
            }
        }
        if let Some(Grab::Move { col, at }) = self.grab
            && !hvis.is_empty()
        {
            let x = self.drop_x(col, at);
            let w = bw * 2;
            let px_x = snap(Bounds::new(x, self.geo.header.y0, x, self.geo.header.y1), s).x0;
            cx.painter.set_clip(hvis);
            cx.painter.fill(
                PxRect::new(px_x - w / 2, head_px.y0, px_x - w / 2 + w, head_px.y1),
                look.focus,
            );
        }
        cx.painter.set_clip(clip);
        if self.model.len() == 0
            && let Some(e) = &self.empty
        {
            e.paint(cx, &look, self.geo.body);
        }
        self.paint_edit(cx);

        self.vbar = None;
        self.hbar = None;
        let min = px(cx.theme.metrics.control_h / 2.0, s);
        let bevel = cx.line(cx.theme.metrics.bevel);
        let drag_v = matches!(self.grab, Some(Grab::Bar { vertical: true, .. }));
        let drag_h = matches!(
            self.grab,
            Some(Grab::Bar {
                vertical: false,
                ..
            })
        );
        if let Some(strip) = self.geo.vstrip {
            let sp = snap(strip, s);
            if let Some(t) = scrollbar::thumb(
                sp.h(),
                self.view_h(),
                self.content_h() as f32,
                self.offset_y as f32,
                min,
            ) {
                cx.painter.set_clip(area);
                scrollbar::paint(
                    cx.painter,
                    &sb,
                    bevel,
                    sp,
                    scrollbar::vertical_rects(sp, t),
                    drag_v,
                );
                self.vbar = Some((sp, t));
            }
        }
        if let Some(strip) = self.geo.hstrip {
            let sp = snap(strip, s);
            if let Some(t) = scrollbar::thumb(
                sp.w(),
                self.geo.body.w(),
                self.content_w(),
                self.offset_x,
                min,
            ) {
                cx.painter.set_clip(area);
                scrollbar::paint(
                    cx.painter,
                    &sb,
                    bevel,
                    sp,
                    scrollbar::horizontal_rects(sp, t),
                    drag_h,
                );
                self.hbar = Some((sp, t));
            }
        }
        cx.painter.set_clip(clip);
    }
}
