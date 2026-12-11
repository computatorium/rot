use super::*;

impl<M: TableModel> Table<M> {
    pub fn begin_edit(&mut self, key: u64, column: usize) -> bool {
        let Some(row) = self.model.row_of_key(key) else {
            return false;
        };
        let Some(c) = self.columns.get(column).filter(|c| c.visible && c.editable) else {
            return false;
        };
        let text = self.model.cell(row, column).text.into_owned();
        let mut edit = crate::edit::TextEdit::new(text.clone());
        match text.rfind('.').filter(|i| c.edit_stem && *i > 0) {
            Some(i) => edit.select(0..i),
            None => edit.select_all(),
        }
        self.editing = Some(CellEdit {
            key,
            col: column,
            edit,
            original: text,
            layout: None,
            origin: (0.0, 0.0),
        });
        self.ensure_visible(row);
        true
    }

    pub fn editing(&self) -> Option<(u64, usize)> {
        self.editing.as_ref().map(|e| (e.key, e.col))
    }

    pub(super) fn end_edit(&mut self, cx: &mut Cx<'_>, commit: bool) {
        let Some(e) = self.editing.take() else { return };
        if commit && e.edit.text() != e.original {
            cx.emit(Event::CellEdited(
                cx.id,
                e.key,
                e.col,
                e.edit.text().to_string(),
            ));
        }
        cx.repaint();
    }

    pub(super) fn edit_input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> Option<bool> {
        let (key, col) = self.editing()?;
        let cell = self
            .model
            .row_of_key(key)
            .and_then(|r| self.cell_bounds(r, col));
        let e = self.editing.as_mut()?;
        let changed = |e: &mut CellEdit| e.layout = None;
        match ev {
            Input::Key(k) => {
                if let Some(c) = cx.edit_command(k) {
                    match c {
                        EditCmd::Copy | EditCmd::Cut if e.edit.has_selection() => {
                            cx.request(Request::SetClipboard(
                                e.edit.selected_text().to_string().into(),
                            ));
                            if c == EditCmd::Cut {
                                e.edit.cut();
                            }
                        }
                        EditCmd::Copy | EditCmd::Cut => {}
                        EditCmd::Paste => cx.request(Request::Paste {
                            target: cx.id,
                            primary: false,
                        }),
                        EditCmd::SelectAll => e.edit.select_all(),
                        EditCmd::Undo => {
                            e.edit.undo();
                        }
                        EditCmd::Redo => {
                            e.edit.redo();
                        }
                    }
                    changed(e);
                    cx.repaint();
                    return Some(true);
                }
                let m = k.mods;
                let ext = m.shift;
                match k.key {
                    Key::Enter => self.end_edit(cx, true),
                    Key::Escape => self.end_edit(cx, false),
                    Key::Tab => return Some(false),
                    Key::Left if m.ctrl => e.edit.step(Step::PrevWord, ext),
                    Key::Right if m.ctrl => e.edit.step(Step::NextWord, ext),
                    Key::Left => e.edit.step(Step::PrevGrapheme, ext),
                    Key::Right => e.edit.step(Step::NextGrapheme, ext),
                    Key::Home => e.edit.step(Step::Start, ext),
                    Key::End => e.edit.step(Step::End, ext),
                    Key::Backspace => {
                        e.edit.backspace(m.ctrl);
                    }
                    Key::Delete => {
                        e.edit.delete(m.ctrl);
                    }
                    _ => {
                        if let Some(t) = k.text.as_deref().filter(|t| {
                            !m.ctrl && !m.alt && !t.is_empty() && !t.chars().any(char::is_control)
                        }) {
                            e.edit.insert(t);
                        }
                    }
                }
                if let Some(e) = self.editing.as_mut() {
                    changed(e);
                }
                cx.repaint();
                Some(true)
            }
            Input::Paste(t) => {
                let clean: String = t.chars().filter(|c| !c.is_control()).collect();
                e.edit.paste(&clean);
                changed(e);
                cx.repaint();
                Some(true)
            }
            Input::Press { x, y, .. } => {
                let inside = cell.is_some_and(|b| b.contains(*x, *y));
                if inside {
                    if let Some(l) = &e.layout {
                        let i = l.hit(x - e.origin.0, y - e.origin.1);
                        e.edit.set_caret(i, cx.mods.shift);
                    }
                    cx.repaint();
                    return Some(true);
                }

                self.end_edit(cx, true);
                None
            }
            Input::Scroll { .. } | Input::FocusOut => {
                self.end_edit(cx, true);
                None
            }
            Input::Release { .. } | Input::PointerMove { .. } => {
                let inside = cell.is_some_and(
                    |b| matches!(ev, Input::PointerMove { x, y } if b.contains(*x, *y)),
                );
                inside.then_some(false)
            }
            _ => None,
        }
    }

    pub(super) fn cell_bounds(&self, row: usize, col: usize) -> Option<Bounds> {
        let (_, _, x0, x1) = self.col_spans().find(|(c, ..)| *c == col)?;
        let d = self.disp_of(row);
        let (top, bot) = (self.row_edge(d), self.row_edge(d + 1));
        Some(Bounds::new(
            x0.max(self.geo.body.x0),
            top.max(self.geo.body.y0),
            x1.min(self.geo.body.x1),
            bot.min(self.geo.body.y1),
        ))
        .filter(|b| b.w() > 0.0 && b.h() > 0.0)
    }

    pub(super) fn paint_edit(&mut self, cx: &mut PaintCx<'_, '_>) {
        let Some(row) = self
            .editing
            .as_ref()
            .and_then(|e| self.model.row_of_key(e.key))
        else {
            return;
        };
        let Some(col) = self.editing.as_ref().map(|e| e.col) else {
            return;
        };
        let Some(b) = self.cell_bounds(row, col) else {
            return;
        };
        let s = cx.scale;
        let look = cx.look(&cx.theme.input);
        let clip = cx.painter.clip();
        let bp = snap(b, s).intersect(&clip);
        if bp.is_empty() {
            return;
        }
        cx.painter.set_clip(bp);
        let bp = snap(b, s);
        if let Some(bg) = look.bg {
            cx.painter.fill(bp, bg);
        }
        let fw = cx.line(cx.theme.metrics.border);
        cx.painter.frame(bp, fw, look.focus);
        let st = cx.theme.text_style(&look);
        let Some(e) = self.editing.as_mut() else {
            return;
        };
        if e.layout.as_ref().is_none_or(|l| l.scale() != s) {
            e.layout = Some(cx.text.layout(e.edit.text(), st, None, s));
        }
        let Some(l) = e.layout.as_ref() else { return };
        let pad = look.pad_x.max(1.0);
        let caret = l.caret(e.edit.caret().min(l.text_len()));
        let inner_w = (b.w() - 2.0 * pad).max(1.0);
        let scroll = (caret.x - inner_w + 1.0).max(0.0);
        let ox = b.x0 + pad - scroll;
        let oy = b.y0 + crate::geom::px((b.h() - l.height()) / 2.0 * s, 1.0) as f32 / s;
        e.origin = (ox, oy);
        let (pxo, pyo) = (
            crate::geom::px(ox * s, 1.0) as f32,
            crate::geom::px(oy * s, 1.0) as f32,
        );
        let inner = bp.inset(fw).intersect(&clip);
        cx.painter.set_clip(inner);
        cx.painter.text(cx.text, l, pxo, pyo, look.fg);
        l.selection_rects_with(e.edit.selection(), |r| {
            let rp = snap(
                Bounds::new(ox + r.x, oy + r.y, ox + r.x + r.w, oy + r.y + r.h),
                s,
            )
            .intersect(&inner);
            if rp.is_empty() {
                return;
            }
            cx.painter.set_clip(rp);
            cx.painter.fill(rp, look.selection);
            cx.painter.text(cx.text, l, pxo, pyo, look.selection_text);
        });
        cx.painter.set_clip(inner);
        if !e.edit.has_selection() {
            let x = px(ox + caret.x, s);
            let y0 = px(oy + caret.y, s);
            let y1 = px(oy + caret.y + caret.h, s);
            cx.painter
                .fill(PxRect::new(x, y0, x + cx.line(1.0), y1), look.fg);
        }
        cx.painter.set_clip(clip);
    }
}
