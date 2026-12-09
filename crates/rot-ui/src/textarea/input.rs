//! Behaviour: keyboard, pointer, wheel, clipboard and IME.

use rot_text::{Motion, TextSystem};

use super::{Drag, Reveal, TextArea};
use crate::scrollbar::{self, Part};
use crate::widget::{
    BUTTON_LEFT, BUTTON_MIDDLE, Cx, EditCmd, Event, ImeState, Input, Key, KeyPress, Request,
};

/// Wheel scroll in rows per detent.
const ROWS_PER_DETENT: f32 = 3.0;
/// The largest selection offered as the primary selection.
const PRIMARY_LIMIT: usize = 4 << 20;

impl TextArea {
    pub(crate) fn handle(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let look = cx.look(&cx.theme.editor);
        self.prepare(cx.text, cx.theme, &look, cx.scale, cx.bounds);
        let version = self.doc.borrow().core.version();
        let used = self.dispatch(cx, ev);
        let changed = self.doc.borrow().core.version() != version;
        if used {
            self.settle(cx, changed);
        }
        used
    }

    /// Tell the application and the platform what an input did.
    fn settle(&mut self, cx: &mut Cx<'_>, changed: bool) {
        self.sync();
        if changed {
            cx.emit(Event::Changed(cx.id));
        }
        if self.caret != self.reported || changed {
            self.reported = self.caret;
            cx.emit(Event::SelectionChanged(cx.id, self.line_col().0));
        }
        let sel = self.selection();
        if sel.is_empty() {
            self.primary = None;
        } else if self.drag != Drag::Text
            && self.primary.as_ref() != Some(&sel)
            && sel.len() <= PRIMARY_LIMIT
        {
            cx.request(Request::SetPrimary(self.selected_text().into()));
            self.primary = Some(sel);
        }
        cx.repaint();
    }

    fn dispatch(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::Key(k) => self.key(cx, k),
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                count,
            } => self.press(cx, *x, *y, *count),
            Input::Press {
                button: BUTTON_MIDDLE,
                x,
                y,
                ..
            } => {
                let i = self.hit(cx.text, *x, *y);
                self.move_to(i, false);
                cx.request_focus();
                if !self.opts.read_only {
                    cx.request(Request::Paste {
                        target: cx.id,
                        primary: true,
                    });
                }
                true
            }
            Input::PointerMove { x, y } => self.pointer_move(cx, *x, *y),
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => {
                self.drag = Drag::None;
                true
            }
            Input::Scroll {
                dx,
                dy,
                steps120_x,
                steps120_y,
            } => {
                if cx.mods.ctrl {
                    return false;
                }
                let lh = self.lh();
                let rows = |steps: i32, px: f32| {
                    if steps != 0 {
                        steps as f32 / 120.0 * ROWS_PER_DETENT * lh
                    } else {
                        px
                    }
                };
                let (mut vy, mut hx) = (rows(*steps120_y, *dy), rows(*steps120_x, *dx));
                if cx.mods.shift && hx == 0.0 {
                    (vy, hx) = (0.0, vy);
                }
                self.scroll_x += hx;
                self.scroll_by(cx.text, vy);
                self.clamp_scroll();
                true
            }
            Input::Paste(t) => self.insert_text(t),
            Input::Commit(t) => {
                self.set_preedit(None);
                self.insert_text(t)
            }
            Input::Preedit { text, cursor } => {
                if self.opts.read_only {
                    return true;
                }
                self.set_preedit((!text.is_empty()).then(|| (text.clone(), *cursor)));
                true
            }
            Input::DeleteSurrounding { before, after } => {
                self.delete_around(*before, *after);
                true
            }
            Input::FocusIn => {
                cx.repaint();
                false
            }
            Input::FocusOut => {
                self.drag = Drag::None;
                self.set_preedit(None);
                self.seal();
                cx.repaint();
                false
            }
            _ => false,
        }
    }

    fn set_preedit(&mut self, p: Option<(String, Option<(usize, usize)>)>) {
        if self.preedit == p {
            return;
        }
        self.preedit = p;
        let line = self.line_col().0;
        self.cache.remove(&line);
    }

    // ── keyboard ────────────────────────────────────────────────────────

    fn command(&mut self, cx: &mut Cx<'_>, c: EditCmd) -> bool {
        match c {
            EditCmd::Copy => {
                if self.has_selection() {
                    cx.request(Request::SetClipboard(self.selected_text().into()));
                }
            }
            EditCmd::Cut => {
                if let Some(t) = self.cut() {
                    cx.request(Request::SetClipboard(t.into()));
                }
            }
            EditCmd::Paste => cx.request(Request::Paste {
                target: cx.id,
                primary: false,
            }),
            EditCmd::SelectAll => {
                self.anchor = 0;
                self.caret = self.len();
                self.goal_x = None;
                self.seal();
            }
            EditCmd::Undo => {
                self.undo();
            }
            EditCmd::Redo => {
                self.redo();
            }
        }
        true
    }

    fn key(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        if let Some(c) = cx.edit_command(k) {
            return self.command(cx, c);
        }
        let m = k.mods;
        let ext = m.shift;
        let ts = &mut *cx.text;
        match k.key {
            Key::Left | Key::Right => {
                let back = k.key == Key::Left;
                if !ext && !m.ctrl && self.has_selection() {
                    let r = self.selection();
                    self.move_to(if back { r.start } else { r.end }, false);
                } else {
                    let to = {
                        let d = self.doc.borrow();
                        let b = &d.core.buf;
                        match (back, m.ctrl) {
                            (true, false) => b.prev_grapheme(self.caret),
                            (false, false) => b.next_grapheme(self.caret),
                            (true, true) => b.prev_word(self.caret),
                            (false, true) => b.next_word(self.caret),
                        }
                    };
                    self.move_to(to, ext);
                }
            }
            Key::Up | Key::Down if m.ctrl => {
                let lh = self.lh();
                self.scroll_by(ts, if k.key == Key::Up { -lh } else { lh });
            }
            Key::Up => self.vertical(ts, -1, ext),
            Key::Down => self.vertical(ts, 1, ext),
            Key::PageUp => self.vertical(ts, -(self.view_rows() as isize - 1).max(1), ext),
            Key::PageDown => self.vertical(ts, (self.view_rows() as isize - 1).max(1), ext),
            Key::Home if m.ctrl => self.move_to(0, ext),
            Key::End if m.ctrl => self.move_to(self.len(), ext),
            Key::Home => {
                let to = self.row_edge(ts, true);
                self.move_to(to, ext);
            }
            Key::End => {
                let to = self.row_edge(ts, false);
                self.move_to(to, ext);
            }
            Key::Backspace => {
                self.backspace(m.ctrl);
            }
            Key::Delete if !m.shift => {
                self.delete(m.ctrl);
            }
            Key::Enter if !m.ctrl && !m.alt => {
                self.newline();
            }
            Key::Tab if !m.ctrl && !m.alt => {
                self.tab(m.shift);
            }
            _ => {
                if m.ctrl || m.alt || m.logo {
                    return false;
                }
                match &k.text {
                    Some(t) if !t.is_empty() && !t.chars().any(char::is_control) => {
                        let t = t.clone();
                        self.type_text(&t);
                    }
                    _ => return false,
                }
            }
        }
        true
    }

    /// Put the caret at `b`; keep the anchor when `extend`.
    pub(crate) fn move_to(&mut self, b: usize, extend: bool) {
        self.caret = self.doc.borrow().core.buf.floor(b);
        if !extend {
            self.anchor = self.caret;
        }
        self.goal_x = None;
        self.seal();
        self.reveal = Some(Reveal::Caret);
    }

    /// Move `delta` visual rows, keeping the horizontal position.
    fn vertical(&mut self, ts: &mut TextSystem, delta: isize, extend: bool) {
        let (to, goal) = self.vertical_target(ts, delta);
        self.move_to(to, extend);
        self.goal_x = Some(goal);
    }

    /// The offset `delta` rows from the caret and the x it aims for.
    fn vertical_target(&mut self, ts: &mut TextSystem, delta: isize) -> (usize, f32) {
        let lh = self.lh();
        let (mut line, rel) = self.line_rel(self.caret);
        self.ensure(ts, line);
        let n = self.line_count();
        let Some(e) = self.cache.get(&line) else {
            return (self.caret, 0.0);
        };
        let c = e.layout.caret(e.tabs.to_disp(rel));
        let goal = self.goal_x.unwrap_or(c.x);
        let mut row = crate::geom::px(c.y / lh, 1.0) as isize + delta;
        loop {
            let rows = self.rows_of(ts, line) as isize;
            if row < 0 {
                if line == 0 {
                    return (0, goal);
                }
                line -= 1;
                row += self.rows_of(ts, line) as isize;
            } else if row >= rows {
                if line + 1 >= n {
                    return (self.len(), goal);
                }
                row -= rows;
                line += 1;
            } else {
                break;
            }
        }
        self.ensure(ts, line);
        let (ls, le) = {
            let d = self.doc.borrow();
            (d.core.buf.line_start(line), d.core.buf.line_end(line))
        };
        let Some(e) = self.cache.get(&line) else {
            return (self.caret, goal);
        };
        let disp = e.layout.hit(goal, row as f32 * lh + lh / 2.0);
        (ls + e.tabs.to_src(disp).min(le - ls), goal)
    }

    /// `(line, offset inside the line)` of byte `b`.
    fn line_rel(&self, b: usize) -> (usize, usize) {
        let d = self.doc.borrow();
        let l = d.core.buf.line_of(b);
        (l, b.saturating_sub(d.core.buf.line_start(l)))
    }

    /// Home/End target: the edge of the visual row; Home on the first row
    /// toggles between the first non-blank and the line start.
    fn row_edge(&mut self, ts: &mut TextSystem, home: bool) -> usize {
        let (line, rel) = self.line_rel(self.caret);
        self.ensure(ts, line);
        let (ls, le, indent_end) = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            (
                b.line_start(line),
                b.line_end(line),
                b.indent_range(line).end,
            )
        };
        let Some(e) = self.cache.get(&line) else {
            return self.caret;
        };
        let disp = e.tabs.to_disp(rel);
        let motion = if home {
            Motion::LineStart
        } else {
            Motion::LineEnd
        };
        let edge = ls + e.tabs.to_src(e.layout.move_caret(disp, motion));
        let edge = edge.min(le);
        if !home {
            return edge;
        }
        if edge > ls {
            return edge;
        }
        if self.caret != indent_end.min(le) && indent_end < le {
            indent_end
        } else {
            ls
        }
    }

    // ── pointer ─────────────────────────────────────────────────────────

    /// Byte offset under a window point (clamped to the view).
    pub(crate) fn hit(&mut self, ts: &mut TextSystem, x: f32, y: f32) -> usize {
        let lh = self.lh();
        let n = self.line_count();
        let y = y.clamp(self.g.view_top, self.g.view_top + self.g.view_h - 1.0);
        let rel_y = y - self.g.view_top + self.top_sub;
        let (mut line, mut acc) = (self.top, 0.0);
        loop {
            let h = self.rows_of(ts, line) as f32 * lh;
            if rel_y < acc + h || line + 1 >= n {
                break;
            }
            acc += h;
            line += 1;
        }
        self.ensure(ts, line);
        let (ls, le) = {
            let d = self.doc.borrow();
            (d.core.buf.line_start(line), d.core.buf.line_end(line))
        };
        let Some(e) = self.cache.get(&line) else {
            return ls;
        };
        let disp = e.layout.hit(
            x - self.g.text_x0 + self.scroll_x,
            (rel_y - acc).clamp(0.0, e.rows as f32 * lh - 1.0),
        );
        (ls + e.tabs.to_src(disp)).min(le)
    }

    fn press(&mut self, cx: &mut Cx<'_>, x: f32, y: f32, count: u8) -> bool {
        let s = cx.scale;
        let (px, py) = (crate::geom::hit_px(x, s), crate::geom::hit_px(y, s));
        if let Some((strip, t)) = self.vbar
            && px >= strip.x0
        {
            let at = py - strip.y0;
            match scrollbar::part(t, at) {
                Part::Thumb => self.drag = Drag::VBar(at - t.pos),
                p => {
                    let o = scrollbar::page_to(
                        self.offset_est(),
                        self.g.view_h,
                        self.lh(),
                        self.max_offset(),
                        p,
                    );
                    self.set_offset_est(o);
                }
            }
            return true;
        }
        if let Some((strip, t)) = self.hbar
            && py >= strip.y0
        {
            let at = px - strip.x0;
            match scrollbar::part(t, at) {
                Part::Thumb => self.drag = Drag::HBar(at - t.pos),
                p => {
                    self.scroll_x = scrollbar::page_to(
                        self.scroll_x,
                        self.g.view_w,
                        self.cw(),
                        self.max_scroll_x(),
                        p,
                    );
                }
            }
            return true;
        }
        cx.request_focus();
        let i = self.hit(cx.text, x, y);
        match count {
            2 => {
                let w = self.doc.borrow().core.buf.word_at(i);
                match w {
                    Some(w) => {
                        self.anchor = w.start;
                        self.caret = w.end;
                        self.seal();
                    }
                    None => self.move_to(i, false),
                }
            }
            3 => {
                let r = {
                    let d = self.doc.borrow();
                    let b = &d.core.buf;
                    let l = b.line_of(i);
                    b.line_start(l)..b.line_next(l)
                };
                self.anchor = r.start;
                self.caret = r.end;
                self.seal();
            }
            _ => {
                self.move_to(i, cx.mods.shift);
                self.drag = Drag::Text;
            }
        }
        true
    }

    fn pointer_move(&mut self, cx: &mut Cx<'_>, x: f32, y: f32) -> bool {
        let s = cx.scale;
        match self.drag {
            Drag::VBar(grab) => {
                if let Some((strip, t)) = self.vbar {
                    let at = crate::geom::hit_px(y, s) - strip.y0 - grab;
                    let o = scrollbar::offset_at(strip.h(), t.len, at, self.max_offset());
                    self.set_offset_est(o);
                }
                true
            }
            Drag::HBar(grab) => {
                if let Some((strip, t)) = self.hbar {
                    let at = crate::geom::hit_px(x, s) - strip.x0 - grab;
                    let o = scrollbar::offset_at(strip.w(), t.len, at, self.max_scroll_x());
                    self.scroll_x = o;
                }
                true
            }
            Drag::Text => {
                // Dragging past an edge scrolls toward it.
                let lh = self.lh();
                let (top, bottom) = (self.g.view_top, self.g.view_top + self.g.view_h);
                if y < top {
                    self.scroll_by(cx.text, (y - top).max(-3.0 * lh) / 2.0);
                } else if y > bottom {
                    self.scroll_by(cx.text, (y - bottom).min(3.0 * lh) / 2.0);
                }
                if !self.opts.wrap {
                    if x < self.g.clip_x0 {
                        self.scroll_x -= (self.g.clip_x0 - x).min(3.0 * self.cw());
                    } else if x > self.g.clip_x1 {
                        self.scroll_x += (x - self.g.clip_x1).min(3.0 * self.cw());
                    }
                    self.clamp_scroll();
                }
                let i = self.hit(cx.text, x, y);
                if i != self.caret {
                    self.caret = i;
                    self.goal_x = None;
                }
                true
            }
            Drag::None => false,
        }
    }

    pub(crate) fn max_offset(&self) -> f32 {
        (self.content_h() - self.g.view_h).max(0.0)
    }

    pub(crate) fn max_scroll_x(&self) -> f32 {
        (self.max_w_seen - self.g.view_w).max(0.0)
    }

    /// Surrounding text for the input method: the caret's line.
    pub(crate) fn ime_state(&self) -> Option<ImeState> {
        if self.opts.read_only {
            return None;
        }
        let d = self.doc.borrow();
        let b = &d.core.buf;
        let line = b.line_of(self.caret);
        let r = b.line_range(line);
        let text = b.slice(r.clone());
        let rel = |p: usize| p.clamp(r.start, r.end) - r.start;
        Some(ImeState {
            text,
            caret: rel(self.caret),
            anchor: rel(self.anchor),
            caret_rect: self.caret_rect,
        })
    }
}
