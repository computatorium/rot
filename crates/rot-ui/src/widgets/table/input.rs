use super::*;

impl<M: TableModel> Table<M> {
    pub(super) fn pick(
        &mut self,
        cx: &mut Cx<'_>,
        row: usize,
        ctrl: bool,
        shift: bool,
        move_only: bool,
    ) {
        let n = self.model.len();
        if n == 0 {
            return;
        }
        let row = row.min(n - 1);
        let old_cursor = self.cursor_row();
        let old_len = self.sel.len();
        let old_single = (old_len == 1)
            .then(|| self.sel.keys().next())
            .flatten()
            .and_then(|k| self.model.row_of_key(k));
        let key = self.model.key(row);
        let (range, changed);
        if self.multi && shift {
            let a = self.anchor_row();
            let model = &self.model;
            self.sel.select_range(&|r| model.key(r), a, row, ctrl);
            (range, changed) = (true, true);
        } else if self.multi && ctrl && move_only {
            self.sel.set_cursor(key);
            (range, changed) = (false, false);
        } else if self.multi && ctrl {
            self.sel.toggle(key);
            (range, changed) = (false, true);
        } else {
            let same = old_len == 1 && self.sel.contains(key);
            self.sel.set_single(key);
            (range, changed) = (false, !same);
        }
        self.cursor_hint = row;
        self.ensure_visible(row);
        if !range && (old_len <= 1 || (self.multi && ctrl)) {
            self.damage_rows(cx, &[old_cursor, old_single, Some(row)]);
        } else {
            cx.repaint();
        }
        if changed {
            cx.emit(Event::RowSelected(cx.id, Some(self.model.key(row))));
        }
    }

    pub(super) fn toggle_node(&mut self, cx: &mut Cx<'_>, row: usize, want: bool) {
        let key = self.model.key(row);
        let e = self.model.set_expanded(row, want);
        if e == Expand::Unchanged {
            return;
        }
        if self.reconcile(Some(key)) {
            let key = self.cursor_row().map(|r| self.model.key(r));
            cx.emit(Event::RowSelected(cx.id, key));
        }
        if e == Expand::NeedsChildren {
            cx.emit(Event::TreeExpandRequested(cx.id, key));
        }
        cx.repaint();
    }

    pub(super) fn context_at_row(&mut self, cx: &mut Cx<'_>, row: usize, x: f32, y: f32) {
        let key = self.model.key(row);
        if !self.sel.contains(key) {
            self.pick(cx, row, false, false, false);
        }
        cx.emit(Event::RowContext(cx.id, Some(key), Point::new(x, y)));
        self.open_context(cx, x, y, false);
    }

    pub(super) fn type_ahead(&mut self, text: &str) -> Option<usize> {
        let n = self.model.len();
        if n == 0 {
            return None;
        }
        self.typed.push_str(&text.to_lowercase());
        let col = self.type_column();
        let cur = self.cursor_row().unwrap_or(0);

        let start = if self.typed.chars().count() == 1 {
            cur + 1
        } else {
            cur
        };
        (0..n).map(|i| (start + i) % n).find(|r| {
            self.model
                .cell(*r, col)
                .text
                .to_lowercase()
                .starts_with(&self.typed)
        })
    }

    pub(super) fn scroll_by(&mut self, dx: f32, dy: f64) -> bool {
        let (ox, oy) = (self.offset_x, self.offset_y);
        self.offset_x = (self.offset_x + dx).clamp(0.0, self.max_x());
        self.offset_y = (self.offset_y + dy).clamp(0.0, self.max_y());
        (ox, oy) != (self.offset_x, self.offset_y)
    }

    pub(super) fn key_input(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        let n = self.model.len();
        let (ctrl, shift) = (k.mods.ctrl, k.mods.shift);
        if k.mods.alt || k.mods.logo {
            return false;
        }
        if k.key == Key::F(2) && !ctrl && !shift {
            let col = self.columns.iter().position(|c| c.visible && c.editable);
            if let (Some(c), Some(r)) = (col, self.cursor_row()) {
                let key = self.model.key(r);
                self.begin_edit(key, c);
                cx.repaint();
                return true;
            }
            return false;
        }
        let printable = k
            .text
            .as_deref()
            .filter(|t| !ctrl && !t.is_empty() && t.chars().all(|c| !c.is_control()));
        if k.key == Key::Escape && !self.typed.is_empty() {
            self.typed.clear();
            return true;
        }
        if printable.is_none() {
            self.typed.clear();
        }
        let page = ((self.view_h() / self.row_h.max(1.0)).floor() as usize)
            .saturating_sub(1)
            .max(1);
        let cur = self.cursor_row();
        let target = match k.key {
            Key::Up => Some(cur.map_or(0, |c| c.saturating_sub(1))),
            Key::Down => Some(cur.map_or(0, |c| c + 1)),
            Key::PageUp => Some(cur.map_or(0, |c| c.saturating_sub(page))),
            Key::PageDown => Some(cur.map_or(0, |c| c + page)),
            Key::Home => Some(0),
            Key::End => Some(n.saturating_sub(1)),
            _ => None,
        };
        if let Some(t) = target {
            if n == 0 {
                return false;
            }
            self.pick(cx, t, ctrl, shift, true);
            return true;
        }
        match k.key {
            Key::Left | Key::Right => {
                let Some(r) = cur.filter(|_| self.model.is_tree()) else {
                    let step = self.row_h * 2.0;
                    let d = if k.key == Key::Left { -step } else { step };
                    if self.scroll_by(d, 0.0) {
                        cx.repaint();
                    }
                    return true;
                };
                let exp = self.model.expanded(r);
                if k.key == Key::Right {
                    match exp {
                        Some(false) => self.toggle_node(cx, r, true),
                        Some(true)
                            if r + 1 < n && self.model.depth(r + 1) > self.model.depth(r) =>
                        {
                            self.pick(cx, r + 1, false, false, false);
                        }
                        _ => {}
                    }
                } else if exp == Some(true) {
                    self.toggle_node(cx, r, false);
                } else if let Some(p) = self.model.parent_row(r) {
                    self.pick(cx, p, false, false, false);
                }
                true
            }
            Key::Enter => {
                let Some(c) = cur else { return false };
                cx.emit(Event::RowActivated(cx.id, self.model.key(c)));
                true
            }
            Key::Space if ctrl || self.typed.is_empty() => {
                let Some(c) = cur else { return false };
                self.pick(cx, c, ctrl, false, false);
                true
            }
            Key::Char('a') if ctrl && self.multi => {
                let model = &self.model;
                self.sel.select_all(n, &|r| model.key(r));
                cx.repaint();
                let key = cur.map(|r| self.model.key(r));
                cx.emit(Event::RowSelected(cx.id, key));
                true
            }
            Key::Menu | Key::F(10) if k.key == Key::Menu || shift => {
                if let Some(c) = cur {
                    let b = self.row_bounds(c).unwrap_or(self.geo.body);
                    self.context_at_row(cx, c, b.x0 + self.row_h, b.y1);
                } else {
                    cx.emit(Event::RowContext(
                        cx.id,
                        None,
                        Point::new(self.geo.body.x0, self.geo.body.y0),
                    ));
                }
                true
            }
            _ => {
                let Some(t) = printable else { return false };
                let t = t.to_string();
                let typed = self.typed.clone();
                if let Some(r) = self.type_ahead(&t) {
                    let buf = self.typed.clone();
                    self.pick(cx, r, false, false, false);
                    self.typed = buf;
                } else {
                    self.typed = typed;
                }
                true
            }
        }
    }

    pub(super) fn bar_press(&mut self, cx: &mut Cx<'_>, x: f32, y: f32) -> bool {
        let (xp, yp) = (px(x, cx.scale), px(y, cx.scale));
        let inside = |s: PxRect| xp >= s.x0 && xp < s.x1 && yp >= s.y0 && yp < s.y1;
        if let Some((s, t)) = self.vbar
            && inside(s)
        {
            let at = yp - s.y0;
            match scrollbar::part(t, at) {
                Part::Thumb => {
                    self.grab = Some(Grab::Bar {
                        vertical: true,
                        at: at - t.pos,
                    });
                }
                p => {
                    let o = scrollbar::page_to(
                        self.offset_y as f32,
                        self.view_h(),
                        self.row_h,
                        self.max_y() as f32,
                        p,
                    );
                    self.offset_y = f64::from(o).clamp(0.0, self.max_y());
                }
            }
            cx.repaint();
            return true;
        }
        if let Some((s, t)) = self.hbar
            && inside(s)
        {
            let at = xp - s.x0;
            match scrollbar::part(t, at) {
                Part::Thumb => {
                    self.grab = Some(Grab::Bar {
                        vertical: false,
                        at: at - t.pos,
                    });
                }
                p => {
                    self.offset_x = scrollbar::page_to(
                        self.offset_x,
                        self.geo.body.w(),
                        self.row_h,
                        self.max_x(),
                        p,
                    );
                }
            }
            cx.repaint();
            return true;
        }
        false
    }

    pub(super) fn click(&mut self, cx: &mut Cx<'_>, row: usize, count: u8) {
        let (ctrl, shift) = (cx.mods.ctrl, cx.mods.shift);
        self.pick(cx, row, ctrl, shift, false);
        let activate = if self.single_click {
            count == 1 && !ctrl && !shift
        } else {
            count == 2
        };
        if activate {
            cx.emit(Event::RowActivated(cx.id, self.model.key(row)));
        }
    }

    pub(super) fn handle_input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let overlay = cx.look(&cx.theme.scrollbar).overlay;
        self.sync(cx.bounds, cx.theme, cx.scale, overlay);
        if let Some(used) = self.edit_input(cx, ev) {
            return used;
        }
        match ev {
            Input::Popup(PopupResult::Chosen(path)) => {
                if let Some(cmd) = self.context.as_mut().and_then(|m| m.activate(path)) {
                    cx.emit(Event::Command(cmd));
                }
                true
            }
            Input::Popup(_) => true,
            Input::Key(k) => self.key_input(cx, k),
            Input::Scroll {
                dx,
                dy,
                steps120_x,
                steps120_y,
            } => {
                let detent = ROWS_PER_DETENT * self.row_h / 120.0;
                let v = if *steps120_y != 0 {
                    *steps120_y as f32 * detent
                } else {
                    *dy
                };
                let h = if *steps120_x != 0 {
                    *steps120_x as f32 * detent
                } else {
                    *dx
                };

                let (h, v) = if self.max_y() <= 0.0 && h == 0.0 {
                    (v, 0.0)
                } else {
                    (h, v)
                };
                let moved = self.scroll_by(h, f64::from(v));
                if moved {
                    cx.repaint();
                }
                moved
            }
            Input::PointerMove { x, y } => {
                let slop = cx.theme.metrics.md;
                if self.reorderable
                    && self.grab.is_none()
                    && let Some(c) = self.press_head
                    && (*x - self.head_press_x).abs() > slop
                {
                    self.press_head = None;
                    self.grab = Some(Grab::Move { col: c, at: *x });
                    cx.repaint_rect(self.geo.header);
                    return true;
                }
                if self.grab.is_none()
                    && let Some(p) = &self.press
                    && ((*x - p.at.x).abs() > slop || (*y - p.at.y).abs() > slop)
                {
                    let key = self.model.key(p.row);
                    self.press = None;
                    cx.emit(Event::DragStarted(cx.id, Some(key)));
                    return true;
                }
                match self.grab {
                    Some(Grab::Move { col, .. }) => {
                        self.grab = Some(Grab::Move { col, at: *x });
                        cx.repaint_rect(self.geo.header);
                        return true;
                    }
                    Some(Grab::Resize {
                        col,
                        start_x,
                        start_w,
                    }) => {
                        let Some(c) = self.columns.get_mut(col) else {
                            return true;
                        };
                        let w = resize_width(start_w, *x - start_x, c.min_w, c.max_w);
                        if w != c.width {
                            c.width = w;
                            c.user_sized = true;
                            self.sync(cx.bounds, cx.theme, cx.scale, overlay);
                            cx.repaint();
                        }
                        return true;
                    }
                    Some(Grab::Bar { vertical, at }) => {
                        if vertical && let Some((s, t)) = self.vbar {
                            let p = px(*y, cx.scale) - s.y0 - at;
                            let o = scrollbar::offset_at(s.h(), t.len, p, self.max_y() as f32);
                            self.offset_y = f64::from(o);
                        } else if let Some((s, t)) = self.hbar {
                            let p = px(*x, cx.scale) - s.x0 - at;
                            self.offset_x = scrollbar::offset_at(s.w(), t.len, p, self.max_x());
                        }
                        cx.repaint();
                        return true;
                    }
                    None => {}
                }
                let row = self.row_at(*x, *y);
                if row != self.hover_row {
                    let old = self.hover_row;
                    self.hover_row = row;
                    self.damage_rows(cx, &[old, row]);
                }
                let head = self.in_header(*y).then(|| self.col_at(*x)).flatten();
                let edge = self.edge_at(*x, *y).is_some();
                if head != self.hover_head || edge != self.hover_edge {
                    self.hover_head = head;
                    self.hover_edge = edge;
                    cx.repaint_rect(self.geo.header);
                }
                false
            }
            Input::PointerLeave => {
                if self.grab.is_none() {
                    let old = self.hover_row.take();
                    self.damage_rows(cx, &[old]);
                    if self.hover_head.take().is_some() || self.hover_edge {
                        self.hover_edge = false;
                        cx.repaint_rect(self.geo.header);
                    }
                }
                false
            }
            Input::Press {
                button,
                x,
                y,
                count,
            } => {
                self.typed.clear();
                if *button == BUTTON_LEFT && self.bar_press(cx, *x, *y) {
                    return true;
                }
                if self.in_header(*y) {
                    if *button == BUTTON_RIGHT {
                        cx.emit(Event::HeaderContext(cx.id, Point::new(*x, *y)));
                        return true;
                    }
                    if *button != BUTTON_LEFT {
                        return false;
                    }
                    if let Some((c, w)) = self
                        .edge_at(*x, *y)
                        .and_then(|c| Some((c, self.columns.get(c)?.width)))
                    {
                        self.grab = Some(Grab::Resize {
                            col: c,
                            start_x: *x,
                            start_w: w,
                        });
                        return true;
                    }
                    self.head_press_x = *x;
                    self.press_head = self.col_at(*x).filter(|c| {
                        self.columns
                            .get(*c)
                            .is_some_and(|c| c.sortable || self.reorderable)
                    });
                    cx.repaint_rect(self.geo.header);
                    return true;
                }
                let Some(row) = self.row_at(*x, *y) else {
                    if *button == BUTTON_RIGHT {
                        cx.emit(Event::RowContext(cx.id, None, Point::new(*x, *y)));
                        return true;
                    }
                    return false;
                };
                if *button == BUTTON_RIGHT {
                    self.context_at_row(cx, row, *x, *y);
                    return true;
                }
                if *button != BUTTON_LEFT {
                    return false;
                }

                let lead = self
                    .col_spans()
                    .find(|(i, ..)| Some(*i) == self.first_visible_col())
                    .map(|(_, _, x0, _)| x0);
                if self.model.is_tree()
                    && self.model.expanded(row).is_some()
                    && let Some(x0) = lead
                {
                    let left =
                        x0 + cx.theme.list.pad_x + self.model.depth(row) as f32 * self.indent();
                    if *x >= left && *x < left + self.indent() {
                        let open = self.model.expanded(row) == Some(true);
                        self.toggle_node(cx, row, !open);
                        return true;
                    }
                }
                if self.drag_source {
                    let key = self.model.key(row);
                    let plain = !cx.mods.ctrl && !cx.mods.shift;
                    let picked = !(plain && self.sel.contains(key));
                    if picked {
                        self.click(cx, row, *count);
                    }
                    self.press = Some(RowPress {
                        row,
                        at: Point::new(*x, *y),
                        count: *count,
                        picked,
                    });
                    return true;
                }
                self.click(cx, row, *count);
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                if let Some(p) = self.press.take()
                    && !p.picked
                {
                    self.click(cx, p.row, p.count);
                }
                match self.grab.take() {
                    Some(Grab::Move { col, at }) => {
                        if self.move_column(col, at) {
                            cx.emit(Event::ColumnsChanged(cx.id));
                        }
                        cx.repaint();
                        return true;
                    }
                    Some(Grab::Resize { .. }) => {
                        cx.emit(Event::ColumnsChanged(cx.id));
                        cx.repaint();
                        return true;
                    }
                    Some(Grab::Bar { .. }) => {
                        cx.repaint();
                        return true;
                    }
                    None => {}
                }
                if let Some(c) = self.press_head.take() {
                    cx.repaint_rect(self.geo.header);
                    if self.in_header(*y)
                        && self.col_at(*x) == Some(c)
                        && self.columns.get(c).is_some_and(|c| c.sortable)
                    {
                        let (col, dir) = next_sort(self.sort, c);
                        self.sort = Some((col, dir));
                        cx.emit(Event::SortRequested(cx.id, col, dir));
                    }
                }
                true
            }
            Input::FocusIn | Input::FocusOut => {
                if matches!(ev, Input::FocusOut) {
                    self.typed.clear();
                }
                let c = self.cursor_row();
                self.damage_rows(cx, &[c]);
                false
            }
            _ => false,
        }
    }
}
