use crate::widget::{Constraint, MeasureCx, Measured};
use rot_text::{Motion, Rect, TextLayout, next_grapheme};

use super::{Button, ButtonStyle};
use crate::edit::{Step, TextEdit};
use crate::geom::{PxRect, px, snap};
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_MIDDLE, CursorShape, Cx, EditCmd, Event, ImeState, Input, Key,
    KeyPress, PaintCx, Request, Role, Widget,
};

const MASK: char = '\u{2022}';
const ICON_SHOW: &str = "view-reveal-symbolic;password-show-on;view-reveal";
const ICON_HIDE: &str = "view-conceal-symbolic;password-show-off;view-conceal";

struct Reveal {
    button: Button,
    over: bool,
    pressed: bool,
}

impl Reveal {
    fn new() -> Reveal {
        Reveal {
            button: Button::icon(ICON_SHOW)
                .style(ButtonStyle::Compact)
                .tooltip("Show"),
            over: false,
            pressed: false,
        }
    }

    fn sync(&mut self, shown: bool) {
        self.button
            .set_icon(if shown { ICON_HIDE } else { ICON_SHOW });
        self.button
            .set_tooltip(Some(if shown { "Hide" } else { "Show" }.into()));
    }
}

pub struct TextInput {
    edit: TextEdit,
    masked: bool,
    shown: bool,
    mono: bool,
    reveal: Option<Reveal>,
    placeholder: String,
    preedit: Option<(String, Option<(usize, usize)>)>,

    scroll_x: f32,
    dragging: bool,
    layout: Option<TextLayout>,
    ph_layout: Option<TextLayout>,

    origin: (f32, f32),
    caret_rect: Rect,

    pub(crate) reserve_right: f32,
    pub(crate) bare: bool,
}

impl TextInput {
    pub fn new() -> TextInput {
        TextInput {
            edit: TextEdit::default(),
            masked: false,
            shown: false,
            mono: false,
            reveal: None,
            placeholder: String::new(),
            preedit: None,
            scroll_x: 0.0,
            dragging: false,
            layout: None,
            ph_layout: None,
            origin: (0.0, 0.0),
            caret_rect: Rect::default(),
            reserve_right: 0.0,
            bare: false,
        }
    }

    pub fn password() -> TextInput {
        TextInput {
            masked: true,
            reveal: Some(Reveal::new()),
            edit: TextEdit::default().secret(),
            ..TextInput::new()
        }
    }

    pub fn without_reveal(mut self) -> TextInput {
        self.reveal = None;
        self
    }

    pub fn mono(mut self) -> TextInput {
        self.mono = true;
        self
    }

    pub fn is_masked(&self) -> bool {
        self.masked
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn set_shown(&mut self, shown: bool) -> bool {
        let changed = self.masked && self.shown != shown;
        if changed {
            self.shown = shown;
            self.layout = None;
            if let Some(r) = &mut self.reveal {
                r.sync(shown);
            }
        }
        changed
    }

    fn look(&self, base: crate::Look) -> crate::Look {
        let mut look = base;
        if self.mono {
            look.face = None;
            look.text = rot_theme::TextRole::Mono;
        }
        look
    }

    fn reveal_box(&self, b: crate::Bounds) -> Option<crate::Bounds> {
        self.reveal.as_ref()?;
        let x1 = b.x1 - self.reserve_right;
        Some(crate::Bounds::new((x1 - b.h()).max(b.x0), b.y0, x1, b.y1))
    }

    fn toggle(&mut self, cx: &mut Cx<'_>) {
        let shown = !self.shown;
        self.set_shown(shown);
        cx.repaint();
    }

    fn hides(&self) -> bool {
        self.masked && !self.shown
    }

    pub fn placeholder(mut self, p: impl Into<String>) -> TextInput {
        self.placeholder = p.into();
        self
    }

    pub fn with_value(mut self, t: impl Into<String>) -> TextInput {
        self.edit.set_text(t);
        self
    }

    pub fn value(&self) -> &str {
        self.edit.text()
    }

    pub fn set_value(&mut self, t: impl Into<String>) -> bool {
        let t = t.into();
        if t == self.edit.text() {
            return false;
        }
        self.edit.set_text(t);
        self.layout = None;
        true
    }

    pub fn select(&mut self, r: std::ops::Range<usize>) -> bool {
        let before = (self.edit.selection(), self.edit.caret());
        self.edit.select(r);
        self.layout = None;
        before != (self.edit.selection(), self.edit.caret())
    }

    pub fn edit(&self) -> &TextEdit {
        &self.edit
    }

    pub fn edit_mut(&mut self) -> &mut TextEdit {
        self.layout = None;
        &mut self.edit
    }

    fn disp_offset(&self, i: usize) -> usize {
        if !self.hides() {
            return i;
        }
        let t = self.edit.text();
        let (mut at, mut n) = (0, 0);
        while at < i.min(t.len()) {
            at = next_grapheme(t, at);
            n += 1;
        }
        n * MASK.len_utf8()
    }

    fn real_offset(&self, j: usize) -> usize {
        if !self.hides() {
            return j;
        }
        let t = self.edit.text();
        let (mut at, mut n) = (0, 0);
        while at < t.len() && n < j / MASK.len_utf8() {
            at = next_grapheme(t, at);
            n += 1;
        }
        at
    }

    fn disp_range(&self, r: std::ops::Range<usize>) -> std::ops::Range<usize> {
        self.disp_offset(r.start)..self.disp_offset(r.end)
    }

    fn display(&self) -> String {
        if self.hides() {
            let n = self.disp_offset(self.edit.text().len()) / MASK.len_utf8();
            return MASK.to_string().repeat(n);
        }
        match &self.preedit {
            Some((p, _)) if !p.is_empty() => {
                let c = self.edit.caret();
                let t = self.edit.text();
                format!("{}{}{}", &t[..c], p, &t[c..])
            }
            _ => self.edit.text().to_string(),
        }
    }

    fn ensure_layout(
        &mut self,
        ts: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        look: &crate::Look,
        scale: f32,
    ) {
        if self.layout.as_ref().is_none_or(|l| l.scale() != scale) {
            let st = theme.text_style(look);
            self.layout = Some(ts.layout(&self.display(), st, None, scale));
        }
        if self.ph_layout.as_ref().is_none_or(|l| l.scale() != scale) {
            let st = theme.text_style(look);
            self.ph_layout = Some(ts.layout(&self.placeholder, st, None, scale));
        }
    }

    fn changed(&mut self, cx: &mut Cx<'_>) {
        self.layout = None;
        cx.emit(Event::Changed(cx.id));
        cx.repaint();
    }

    fn moved(&mut self, cx: &mut Cx<'_>) {
        if self.edit.has_selection() && !self.masked {
            cx.request(Request::SetPrimary(
                self.edit.selected_text().to_string().into(),
            ));
        }
        cx.repaint();
    }

    fn insert(&mut self, cx: &mut Cx<'_>, s: &str, typed: bool) {
        let clean: String = s
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let done = if typed {
            self.edit.insert(&clean)
        } else {
            self.edit.paste(&clean)
        };
        if done {
            self.changed(cx);
        }
    }

    fn command(&mut self, cx: &mut Cx<'_>, c: EditCmd) {
        match c {
            EditCmd::Copy | EditCmd::Cut if self.masked => {}
            EditCmd::Copy => {
                if self.edit.has_selection() {
                    cx.request(Request::SetClipboard(
                        self.edit.selected_text().to_string().into(),
                    ));
                }
            }
            EditCmd::Cut => {
                if self.edit.has_selection() {
                    cx.request(Request::SetClipboard(
                        self.edit.selected_text().to_string().into(),
                    ));
                    self.edit.cut();
                    self.changed(cx);
                }
            }
            EditCmd::Paste => cx.request(Request::Paste {
                target: cx.id,
                primary: false,
            }),
            EditCmd::SelectAll => {
                self.edit.select_all();
                self.moved(cx);
            }
            EditCmd::Undo => {
                if self.edit.undo() {
                    self.changed(cx);
                }
            }
            EditCmd::Redo => {
                if self.edit.redo() {
                    self.changed(cx);
                }
            }
        }
    }

    fn hit(&self, x: f32, y: f32) -> usize {
        match &self.layout {
            Some(l) if self.preedit.is_none() => {
                self.real_offset(l.hit(x - self.origin.0, y - self.origin.1))
            }
            _ => self.edit.caret(),
        }
    }

    fn key(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        if let Some(c) = cx.edit_command(k) {
            self.command(cx, c);
            return true;
        }
        let m = k.mods;
        let ext = m.shift;
        let rtl = self.layout.as_ref().is_some_and(TextLayout::is_rtl);
        match k.key {
            Key::Left | Key::Right if m.ctrl => {
                if self.masked {
                    let to = if (k.key == Key::Left) != rtl {
                        Step::Start
                    } else {
                        Step::End
                    };
                    self.edit.step(to, ext);
                    self.moved(cx);
                    return true;
                }
                let back = (k.key == Key::Left) != rtl;
                self.edit
                    .step(if back { Step::PrevWord } else { Step::NextWord }, ext);
                self.moved(cx);
            }
            Key::Left | Key::Right => {
                if !ext && self.edit.has_selection() {
                    let r = self.edit.selection();
                    let left_edge = (k.key == Key::Left) != rtl;
                    self.edit
                        .set_caret(if left_edge { r.start } else { r.end }, false);
                } else if let Some(l) = &self.layout {
                    let mo = if k.key == Key::Left {
                        Motion::Left
                    } else {
                        Motion::Right
                    };
                    let i = l.move_caret(self.disp_offset(self.edit.caret()), mo);
                    let i = self.real_offset(i);
                    self.edit.set_caret(i, ext);
                }
                self.moved(cx);
            }
            Key::Home => {
                self.edit.step(Step::Start, ext);
                self.moved(cx);
            }
            Key::End => {
                self.edit.step(Step::End, ext);
                self.moved(cx);
            }
            Key::Backspace => {
                if self.edit.backspace(m.ctrl) {
                    self.changed(cx);
                }
            }
            Key::Delete if !m.shift => {
                if self.edit.delete(m.ctrl) {
                    self.changed(cx);
                }
            }
            Key::Enter => cx.emit(Event::Submitted(cx.id)),
            _ => {
                if m.ctrl || m.alt || m.logo {
                    return false;
                }
                match &k.text {
                    Some(t) if !t.is_empty() && !t.chars().any(char::is_control) => {
                        let t = t.clone();
                        self.insert(cx, &t, true);
                    }
                    _ => return false,
                }
            }
        }
        true
    }
}

impl Default for TextInput {
    fn default() -> Self {
        TextInput::new()
    }
}

impl Widget for TextInput {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let h = cx.theme.metrics.control_h;
        let look = self.look(cx.look(&cx.theme.input));
        Measured::from((h * 6.0, h)).with_baseline(super::control_baseline(cx, &look, h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = self.look(cx.look(&cx.theme.input));
        let reserve = self.reserve_right + self.reveal.as_ref().map_or(0.0, |_| cx.bounds.h());
        let inner_px = if self.bare {
            cx.px
        } else {
            if let Some(bg) = look.bg {
                cx.painter.fill(cx.px, bg);
            }
            super::control_frame(cx, &look, cx.px, false)
        };
        self.ensure_layout(cx.text, cx.theme, &look, cx.scale);
        let s = cx.scale;
        let pad = look.pad_x;
        let inner_w = (cx.bounds.w() - 2.0 * pad - reserve).max(0.0);
        let Some(l) = self.layout.as_ref() else {
            return;
        };

        let disp_caret = self.edit.caret()
            + self
                .preedit
                .as_ref()
                .and_then(|(_, c)| c.map(|c| c.1))
                .unwrap_or(0);
        let caret = l.caret(self.disp_offset(disp_caret).min(l.text_len()));
        if caret.x - self.scroll_x > inner_w - 1.0 {
            self.scroll_x = caret.x - inner_w + 1.0;
        }
        if caret.x < self.scroll_x {
            self.scroll_x = caret.x;
        }
        if l.width() <= inner_w {
            self.scroll_x = 0.0;
        }
        let ox = cx.bounds.x0 + pad - self.scroll_x;
        let (_, pyo) = super::text_origin(cx.bounds, cx.px, 0, l, s);
        let oy = pyo / s;
        self.origin = (ox, oy);
        let pxo = crate::geom::px(ox * s, 1.0) as f32;
        let clip = cx.painter.clip();
        let mut text_px = inner_px;
        text_px.x1 -= crate::geom::px(reserve, s);
        let text_clip = clip.intersect(&text_px);
        cx.painter.set_clip(text_clip);
        if self.edit.text().is_empty() && self.preedit.is_none() {
            if let Some(ph) = self.ph_layout.as_ref() {
                cx.painter.text(cx.text, ph, pxo, pyo, look.muted);
            }
        } else {
            cx.painter.text(cx.text, l, pxo, pyo, look.fg);

            if self.edit.has_selection() && self.preedit.is_none() {
                l.selection_rects_with(self.disp_range(self.edit.selection()), |r| {
                    let rp = snap(
                        crate::geom::Bounds::new(
                            ox + r.x,
                            oy + r.y,
                            ox + r.x + r.w,
                            oy + r.y + r.h,
                        ),
                        s,
                    )
                    .intersect(&text_clip);
                    if rp.is_empty() {
                        return;
                    }
                    cx.painter.set_clip(rp);
                    cx.painter
                        .fill(rp, look.text_selection(cx.focused && cx.window_focused));
                    cx.painter.text(cx.text, l, pxo, pyo, look.fg);
                });
                cx.painter.set_clip(text_clip);
            }

            if let Some((p, _)) = &self.preedit
                && !p.is_empty()
            {
                let c0 = self.edit.caret();
                let lw = cx.line(1.0);
                l.selection_rects_with(c0..c0 + p.len(), |r| {
                    let y = px(oy + r.y + r.h, s) - lw;
                    let x0 = px(ox + r.x, s);
                    let x1 = px(ox + r.x + r.w, s);
                    cx.painter.fill(PxRect::new(x0, y, x1, y + lw), look.fg);
                });
            }
        }
        self.caret_rect = Rect::new(ox + caret.x, oy + caret.y, caret.w, caret.h);
        if cx.focused && cx.window_focused && !self.edit.has_selection() {
            let x = px(ox + caret.x, s);
            let r = PxRect::new(
                x,
                px(oy + caret.y, s),
                x + cx.line(1.0),
                px(oy + caret.y + caret.h, s),
            );
            cx.painter.fill(r, look.fg);
        }
        cx.painter.set_clip(clip);
        if let Some(b) = self.reveal_box(cx.bounds) {
            let bv = cx.theme.metrics.bevel;
            let b = b.inset(bv, bv);
            if let Some(r) = &mut self.reveal {
                let (over, pressed) = (r.over && !cx.disabled, r.pressed);
                cx.part(b, false, over, |p| {
                    p.pressed = pressed;
                    r.button.paint(p);
                });
            }
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let rb = self.reveal_box(cx.bounds);
        let on_reveal = |x: f32, y: f32| rb.is_some_and(|b| b.contains(x, y));
        match ev {
            Input::Key(k) => self.key(cx, k),
            Input::PointerMove { x, y } if self.reveal.is_some() && !self.dragging => {
                let over = on_reveal(*x, *y);
                if let Some(r) = &mut self.reveal
                    && r.over != over
                {
                    r.over = over;
                    cx.repaint();
                }
                false
            }
            Input::PointerLeave => {
                if let Some(r) = &mut self.reveal
                    && (r.over || r.pressed)
                {
                    r.over = false;
                    r.pressed = false;
                    cx.repaint();
                }
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if on_reveal(*x, *y) => {
                if let Some(r) = &mut self.reveal {
                    r.pressed = true;
                }
                cx.request_focus();
                cx.repaint();
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if self.reveal.as_ref().is_some_and(|r| r.pressed) => {
                if let Some(r) = &mut self.reveal {
                    r.pressed = false;
                }
                if on_reveal(*x, *y) {
                    self.toggle(cx);
                }
                cx.repaint();
                true
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                count,
            } => {
                let i = self.hit(*x, *y);
                match count {
                    2 if self.masked => self.edit.select_all(),
                    2 => self.edit.select_word_at(i),
                    3 => self.edit.select_all(),
                    _ => {
                        self.edit.set_caret(i, false);
                        self.dragging = true;
                    }
                }
                cx.request_focus();
                cx.repaint();
                true
            }
            Input::Press {
                button: BUTTON_MIDDLE,
                x,
                y,
                ..
            } => {
                let i = self.hit(*x, *y);
                self.edit.set_caret(i, false);
                cx.request_focus();
                if !self.masked {
                    cx.request(Request::Paste {
                        target: cx.id,
                        primary: true,
                    });
                }
                true
            }
            Input::PointerMove { x, y } if self.dragging => {
                let i = self.hit(*x, *y);
                if i != self.edit.caret() {
                    self.edit.set_caret(i, true);
                    cx.repaint();
                }
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => {
                self.dragging = false;
                self.moved(cx);
                true
            }
            Input::Paste(t) => {
                let t = t.clone();
                self.insert(cx, &t, false);
                true
            }
            Input::Commit(t) => {
                self.preedit = None;
                let t = t.clone();
                self.insert(cx, &t, false);
                true
            }
            Input::Preedit { .. } if self.masked => true,
            Input::Preedit { text, cursor } => {
                self.preedit = if text.is_empty() {
                    None
                } else {
                    Some((text.clone(), *cursor))
                };
                self.layout = None;
                cx.repaint();
                true
            }
            Input::DeleteSurrounding { before, after } => {
                if self.edit.delete_surrounding(*before, *after) {
                    self.changed(cx);
                }
                true
            }
            Input::FocusIn => {
                cx.repaint();
                false
            }
            Input::FocusOut => {
                self.dragging = false;
                if self.preedit.take().is_some() {
                    self.layout = None;
                }
                cx.repaint();
                false
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        if self.reveal.as_ref().is_some_and(|r| r.over) {
            CursorShape::Pointer
        } else {
            CursorShape::Text
        }
    }

    fn tooltip(&self) -> Option<(String, crate::Bounds)> {
        let r = self.reveal.as_ref().filter(|r| r.over)?;
        Widget::tooltip(&r.button)
    }

    fn invalidate(&mut self) {
        if let Some(r) = &mut self.reveal {
            r.button.invalidate();
        }
        self.layout = None;
        self.ph_layout = None;
    }

    fn access(&self) -> Access {
        Access {
            role: if self.masked {
                Role::PasswordInput
            } else {
                Role::TextInput
            },
            label: (!self.placeholder.is_empty()).then(|| self.placeholder.clone()),
            value: (!self.masked).then(|| self.edit.text().to_string()),
            ..Access::default()
        }
    }

    fn ime(&self) -> Option<ImeState> {
        if self.masked {
            return None;
        }
        Some(ImeState {
            text: self.edit.text().to_string(),
            caret: self.edit.caret(),
            anchor: self.edit.anchor(),
            caret_rect: self.caret_rect,
        })
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Text(self.edit.text().to_string()))
    }
}
