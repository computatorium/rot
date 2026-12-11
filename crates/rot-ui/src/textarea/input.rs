use rot_text::{Motion, TextSystem};

use super::lines::Line;
use super::sel::Sel;
use super::{Drag, Reveal, TextArea};
use crate::scrollbar::{self, Part};
use crate::widget::{
    BUTTON_LEFT, BUTTON_MIDDLE, Cx, EditCmd, Event, ImeState, Input, Key, KeyPress, Mods, Request,
};

const ROWS_PER_DETENT: f32 = 3.0;

const PRIMARY_LIMIT: usize = 4 << 20;

impl TextArea {
    pub(crate) fn handle(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let look = cx.look(&cx.theme.editor);
        self.prepare(cx.text, cx.theme, &look, cx.scale, cx.bounds);
        let version = self.doc.borrow().core.version();
        let before = self.shown();
        let used = self.dispatch(cx, ev);
        let changed = self.doc.borrow().core.version() != version;
        if used {
            self.settle(cx, changed);
            if matches!(ev, Input::Preedit { .. }) {
                cx.repaint();
            } else {
                self.damage_since(cx, &before, version);
            }
        }
        used
    }

    fn settle(&mut self, cx: &mut Cx<'_>, changed: bool) {
        self.sync();
        if changed {
            cx.emit(Event::Changed(cx.id));
        }
        let caret = self.caret();
        if caret != self.reported || changed {
            self.reported = caret;
            cx.emit(Event::SelectionChanged(cx.id, self.line_col().0));
        }
        let sel = self.selection();
        if sel.is_empty() {
            self.x_primary = None;
        } else if self.drag == Drag::None
            && self.x_primary.as_ref() != Some(&sel)
            && sel.len() <= PRIMARY_LIMIT
        {
            cx.request(Request::SetPrimary(self.selected_text().into()));
            self.x_primary = Some(sel);
        }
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
            Input::PasteData { mime, data } if mime == super::RICH_MIME => {
                match self.paste_rich(data) {
                    Some(done) => done,
                    None => {
                        cx.request(Request::PasteAs {
                            target: cx.id,
                            primary: false,
                            mimes: crate::clipboard::text_mimes(),
                        });
                        false
                    }
                }
            }
            Input::PasteData { mime, data } if mime == super::HTML_MIME => self.paste_html(data),
            Input::PasteData { mime, data } if crate::TEXT_MIMES.contains(&mime.as_str()) => {
                self.insert_text(&crate::clipboard::decode_text(mime, data))
            }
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
            Input::Popup(r) => {
                match r {
                    crate::popup::PopupResult::Index(i) => {
                        self.complete_chosen(*i);
                    }
                    _ => self.complete_dismissed(),
                }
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

    fn command(&mut self, cx: &mut Cx<'_>, c: EditCmd) -> bool {
        match c {
            EditCmd::Copy => {
                if let Some(d) = self.clip_data() {
                    cx.request(Request::SetClipboard(d));
                }
            }
            EditCmd::Cut => {
                if let Some(d) = self.clip_data()
                    && self.cut().is_some()
                {
                    cx.request(Request::SetClipboard(d));
                }
            }
            EditCmd::Paste if self.is_rich() => cx.request(Request::PasteAs {
                target: cx.id,
                primary: false,
                mimes: super::PASTE_MIMES
                    .iter()
                    .map(|m| (*m).to_string())
                    .collect(),
            }),
            EditCmd::Paste => cx.request(Request::Paste {
                target: cx.id,
                primary: false,
            }),
            EditCmd::SelectAll => {
                let n = self.len();
                self.sels.set_one(Sel::new(0, n));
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
            Key::Escape if m == Mods::default() && self.sels.len() > 1 => {
                self.collapse_selections();
            }
            Key::Left | Key::Right => {
                let back = k.key == Key::Left;
                let doc = std::rc::Rc::clone(&self.doc);
                self.move_each(ts, ext, |_, _, s| {
                    if !ext && !m.ctrl && !s.is_empty() {
                        let r = s.range();
                        return (if back { r.start } else { r.end }, None);
                    }
                    let d = doc.borrow();
                    let b = &d.core.buf;
                    let to = match (back, m.ctrl) {
                        (true, false) => b.prev_grapheme(s.caret),
                        (false, false) => b.next_grapheme(s.caret),
                        (true, true) => b.prev_word(s.caret),
                        (false, true) => b.next_word(s.caret),
                    };
                    (to, None)
                });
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
            Key::Home | Key::End => {
                let home = k.key == Key::Home;
                self.move_each(ts, ext, |t, ts, s| (t.row_edge(ts, s.caret, home), None));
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
            Key::Tab if self.opts.tab_indents && !m.ctrl && !m.alt => {
                self.tab(m.shift);
            }
            Key::Tab if !self.opts.tab_indents && m.ctrl && !m.alt && !m.shift => {
                self.type_text("\t");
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

    pub(crate) fn move_to(&mut self, b: usize, extend: bool) {
        let to = self.doc.borrow().core.buf.floor(b);
        let p = self.sels.primary();
        let anchor = if extend { p.anchor } else { to };
        self.sels.set_one(Sel::new(anchor, to));
        self.seal();
        self.reveal = Some(Reveal::Caret);
    }

    fn move_each(
        &mut self,
        ts: &mut TextSystem,
        extend: bool,
        mut f: impl FnMut(&mut TextArea, &mut TextSystem, Sel) -> (usize, Option<f32>),
    ) {
        let n = self.sels.len();
        let mut moved = Vec::with_capacity(n);
        for i in 0..n {
            let Some(s) = self.sels.iter().nth(i).copied() else {
                break;
            };
            let (to, goal) = f(self, ts, s);
            let to = self.doc.borrow().core.buf.floor(to);
            let anchor = if extend { s.anchor } else { to };
            moved.push(Sel {
                anchor,
                caret: to,
                goal_x: goal,
            });
        }
        let main = self.sels.main_index();
        let doc = std::rc::Rc::clone(&self.doc);
        let d = doc.borrow();
        self.sels.set_all(moved, main, |p| d.core.buf.floor(p));
        drop(d);
        self.seal();
        self.reveal = Some(Reveal::Caret);
    }

    fn vertical(&mut self, ts: &mut TextSystem, delta: isize, extend: bool) {
        self.move_each(ts, extend, |t, ts, s| {
            let (to, goal) = t.vertical_target(ts, s, delta);
            (to, Some(goal))
        });
    }

    fn row_count(&mut self, ts: &mut TextSystem, line: usize) -> usize {
        if !self.opts.wrap {
            return 1;
        }
        self.ensure(ts, line);
        self.cache.get(&line).map_or(1, Line::rows)
    }

    fn vertical_target(&mut self, ts: &mut TextSystem, s: Sel, delta: isize) -> (usize, f32) {
        let (mut line, rel) = self.line_rel(s.caret);
        self.ensure(ts, line);
        let n = self.line_count();
        let Some(e) = self.cache.get(&line) else {
            return (s.caret, 0.0);
        };
        let c = e.layout.caret(e.to_disp(rel));
        let goal = s.goal_x.unwrap_or(c.x);
        let mut row = e.row_at(c.y + c.h / 2.0).0 as isize + delta;
        loop {
            let rows = self.row_count(ts, line) as isize;
            if row < 0 {
                if line == 0 {
                    return (0, goal);
                }
                line -= 1;
                row += self.row_count(ts, line) as isize;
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
            return (s.caret, goal);
        };
        let (y, h) = e.row(row as usize).unwrap_or((0.0, e.h));
        let disp = e.layout.hit(goal, y + h / 2.0);
        (ls + e.to_src(disp).min(le - ls), goal)
    }

    fn line_rel(&self, b: usize) -> (usize, usize) {
        let d = self.doc.borrow();
        let l = d.core.buf.line_of(b);
        (l, b.saturating_sub(d.core.buf.line_start(l)))
    }

    fn row_edge(&mut self, ts: &mut TextSystem, caret: usize, home: bool) -> usize {
        let (line, rel) = self.line_rel(caret);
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
            return caret;
        };
        let disp = e.to_disp(rel);
        let motion = if home {
            Motion::LineStart
        } else {
            Motion::LineEnd
        };
        let edge = ls + e.to_src(e.layout.move_caret(disp, motion));
        let edge = edge.min(le);
        if !home {
            return edge;
        }
        if edge > ls {
            return edge;
        }
        if caret != indent_end.min(le) && indent_end < le {
            indent_end
        } else {
            ls
        }
    }

    pub(crate) fn hit(&mut self, ts: &mut TextSystem, x: f32, y: f32) -> usize {
        let (line, x, y) = self.locate(ts, x, y);
        self.hit_line(ts, line, x, y)
    }

    fn hit_line(&mut self, ts: &mut TextSystem, line: usize, x: f32, y: f32) -> usize {
        self.ensure(ts, line);
        let (ls, le) = {
            let d = self.doc.borrow();
            (d.core.buf.line_start(line), d.core.buf.line_end(line))
        };
        let Some(e) = self.cache.get(&line) else {
            return ls;
        };
        let disp = e.layout.hit(x, y.clamp(0.0, (e.h - 1.0).max(0.0)));
        (ls + e.to_src(disp)).min(le)
    }

    fn locate(&mut self, ts: &mut TextSystem, x: f32, y: f32) -> (usize, f32, f32) {
        let n = self.line_count();
        let y = y.clamp(self.g.view_top, self.g.view_top + self.g.view_h - 1.0);
        let rel_y = y - self.g.view_top + self.top_sub;
        let (mut line, mut acc) = (self.top, 0.0);
        loop {
            let h = self.height_of(ts, line);
            if rel_y < acc + h || line + 1 >= n {
                break;
            }
            acc += h;
            line += 1;
        }
        (line, x - self.g.text_x0 + self.scroll_x, rel_y - acc)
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
        let (line, lx, ly) = self.locate(cx.text, x, y);
        let i = self.hit_line(cx.text, line, lx, ly);
        if self.is_rich() && count == 1 && !cx.mods.alt && !cx.mods.shift {
            let marker = self
                .cache
                .get(&line)
                .is_some_and(|e| e.lead > 0 && e.layout.hit(lx, ly) < e.lead);
            if marker && self.toggle_check(line) {
                return true;
            }
            if cx.mods.ctrl
                && let Some(link) = self.link_at(i)
            {
                cx.emit(Event::LinkActivated(cx.id, link));
                return true;
            }
        }
        if cx.mods.alt && !cx.mods.ctrl && count == 1 {
            self.column_base.clear();
            self.column_base.extend(self.sels.iter().copied());
            if !self.sels.remove_at(i) {
                let doc = std::rc::Rc::clone(&self.doc);
                let d = doc.borrow();
                self.sels.add(Sel::at(i), |p| d.core.buf.floor(p));
            }
            self.seal();
            self.drag = Drag::Column {
                line,
                x: lx,
                press: (x, y),
                live: false,
            };
            return true;
        }
        match count {
            2 => {
                let w = self.doc.borrow().core.buf.word_at(i);
                match w {
                    Some(w) => {
                        self.sels.set_one(Sel::new(w.start, w.end));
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
                self.sels.set_one(Sel::new(r.start, r.end));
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
            Drag::Column {
                line,
                x: x0,
                press,
                live,
            } => {
                let slop = cx.theme.metrics.md;
                if !live && (x - press.0).abs() <= slop && (y - press.1).abs() <= slop {
                    return false;
                }
                self.drag = Drag::Column {
                    line,
                    x: x0,
                    press,
                    live: true,
                };
                self.autoscroll(cx, x, y);
                let (to, x1, _) = self.locate(cx.text, x, y);
                self.column(cx.text, line, x0, to, x1);
                true
            }
            Drag::Text => {
                self.autoscroll(cx, x, y);
                let i = self.hit(cx.text, x, y);
                let p = self.sels.primary();
                if i != p.caret {
                    let doc = std::rc::Rc::clone(&self.doc);
                    let d = doc.borrow();
                    self.sels
                        .set_primary(Sel::new(p.anchor, i), |q| d.core.buf.floor(q));
                }
                true
            }
            Drag::None => false,
        }
    }

    fn column(&mut self, ts: &mut TextSystem, from: usize, x0: f32, to: usize, x1: f32) {
        let (lo, hi) = (from.min(to), from.max(to));
        let mut all = Vec::with_capacity(self.column_base.len() + hi - lo + 1);
        all.extend_from_slice(&self.column_base);
        let first = all.len();
        for line in lo..=hi {
            let a = self.hit_line(ts, line, x0, 0.0);
            let c = self.hit_line(ts, line, x1, 0.0);
            all.push(Sel::new(a, c));
        }
        let main = if to >= from { all.len() - 1 } else { first };
        let doc = std::rc::Rc::clone(&self.doc);
        let d = doc.borrow();
        self.sels.set_all(all, main, |p| d.core.buf.floor(p));
    }

    fn autoscroll(&mut self, cx: &mut Cx<'_>, x: f32, y: f32) {
        {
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
        }
    }

    pub(crate) fn max_offset(&self) -> f32 {
        (self.content_h() - self.g.view_h).max(0.0)
    }

    pub(crate) fn max_scroll_x(&self) -> f32 {
        (self.max_w_seen - self.g.view_w).max(0.0)
    }

    pub(crate) fn ime_state(&self) -> Option<ImeState> {
        if self.opts.read_only {
            return None;
        }
        let d = self.doc.borrow();
        let b = &d.core.buf;
        let p = self.sels.primary();
        let line = b.line_of(p.caret);
        let r = b.line_range(line);
        let text = b.slice(r.clone());
        let rel = |q: usize| q.clamp(r.start, r.end) - r.start;
        Some(ImeState {
            text,
            caret: rel(p.caret),
            anchor: rel(p.anchor),
            caret_rect: self.caret_rect,
        })
    }
}
