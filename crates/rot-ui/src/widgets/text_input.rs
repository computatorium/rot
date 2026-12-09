use rot_text::{Motion, Rect, TextLayout, next_grapheme};

use crate::edit::{Step, TextEdit};
use crate::geom::{PxRect, snap};
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_MIDDLE, CursorShape, Cx, Event, ImeState, Input, Key, KeyPress,
    PaintCx, Request, Role, Widget,
};

/// What a masked field shows for each grapheme; the font stack falls back
/// to another face when the primary one lacks it.
const MASK: char = '\u{2022}';

/// Single-line text field: caret, selection, visual (bidi) and word
/// movement, clipboard and primary selection, IME preedit.
///
/// [`TextInput::password`] makes a masked field: one bullet per grapheme, no
/// copy, cut or primary selection, no IME, no value in the accessibility
/// tree, and the old text is overwritten when it is replaced or dropped.
pub struct TextInput {
    edit: TextEdit,
    masked: bool,
    placeholder: String,
    preedit: Option<(String, Option<(usize, usize)>)>,
    /// Horizontal scroll of the text inside the field (logical px).
    scroll_x: f32,
    dragging: bool,
    layout: Option<TextLayout>,
    ph_layout: Option<TextLayout>,
    /// Text origin from the last paint (logical, window coordinates).
    origin: (f32, f32),
    caret_rect: Rect,
    /// Logical px at the right kept free of text (a search field's clear
    /// button).
    pub(crate) reserve_right: f32,
}

impl TextInput {
    pub fn new() -> TextInput {
        TextInput {
            edit: TextEdit::default(),
            masked: false,
            placeholder: String::new(),
            preedit: None,
            scroll_x: 0.0,
            dragging: false,
            layout: None,
            ph_layout: None,
            origin: (0.0, 0.0),
            caret_rect: Rect::default(),
            reserve_right: 0.0,
        }
    }

    /// A masked field for secrets.
    pub fn password() -> TextInput {
        TextInput {
            masked: true,
            ..TextInput::new()
        }
    }

    pub fn is_masked(&self) -> bool {
        self.masked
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

    /// Replace the text (caret at the end); true if it changed. Typing
    /// in progress is not disturbed by an equal value.
    pub fn set_value(&mut self, t: impl Into<String>) -> bool {
        let t = t.into();
        if t == self.edit.text() {
            return false;
        }
        self.edit.set_text(t);
        self.layout = None;
        true
    }

    /// Select this byte range of the text.
    pub fn select(&mut self, r: std::ops::Range<usize>) {
        self.edit.select(r);
        self.layout = None;
    }

    /// The editing model (caret, selection).
    pub fn edit(&self) -> &TextEdit {
        &self.edit
    }

    pub fn edit_mut(&mut self) -> &mut TextEdit {
        self.layout = None;
        &mut self.edit
    }

    /// Byte offset in the masked display of real offset `i`.
    fn disp_offset(&self, i: usize) -> usize {
        if !self.masked {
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

    /// Real byte offset of masked display offset `j`.
    fn real_offset(&self, j: usize) -> usize {
        if !self.masked {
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

    /// Text as displayed: the preedit string sits at the caret.
    fn display(&self) -> String {
        if self.masked {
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
            self.layout = Some(ts.layout(&self.display(), &st, None, scale));
        }
        if self.ph_layout.as_ref().is_none_or(|l| l.scale() != scale) {
            let st = theme.text_style(look);
            self.ph_layout = Some(ts.layout(&self.placeholder, &st, None, scale));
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

    fn insert(&mut self, cx: &mut Cx<'_>, s: &str) {
        // Single line: line breaks and tabs become spaces.
        let clean: String = s
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if self.edit.insert(&clean) {
            self.changed(cx);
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

    // ROT-GAP(ui-shortcuts): editing shortcuts (Ctrl+A/C/X/V, Shift/Ctrl+
    // Insert, Shift+Delete) are fixed here, not looked up in the window's
    // shortcut registry, so they cannot be rebound.
    fn key(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        let m = k.mods;
        let ext = m.shift;
        let rtl = self.layout.as_ref().is_some_and(TextLayout::is_rtl);
        match k.key {
            Key::Left | Key::Right if m.ctrl => {
                // A masked field does not reveal word boundaries.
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
            // A masked field never puts its text on the clipboard.
            Key::Delete if m.shift && !m.ctrl && self.masked => {}
            Key::Char('c' | 'x') if m.ctrl && !m.alt && self.masked => {}
            Key::Insert if m.ctrl && !m.shift && self.masked => {}
            Key::Delete if m.shift && !m.ctrl => {
                if self.edit.has_selection() {
                    cx.request(Request::SetClipboard(
                        self.edit.selected_text().to_string().into(),
                    ));
                    self.edit.backspace(false);
                    self.changed(cx);
                }
            }
            Key::Delete => {
                if self.edit.delete(m.ctrl) {
                    self.changed(cx);
                }
            }
            Key::Enter => cx.emit(Event::Submitted(cx.id)),
            Key::Char('a') if m.ctrl && !m.alt => {
                self.edit.select_all();
                self.moved(cx);
            }
            Key::Char('c') if m.ctrl && !m.alt => {
                if self.edit.has_selection() {
                    cx.request(Request::SetClipboard(
                        self.edit.selected_text().to_string().into(),
                    ));
                }
            }
            Key::Char('x') if m.ctrl && !m.alt => {
                if self.edit.has_selection() {
                    cx.request(Request::SetClipboard(
                        self.edit.selected_text().to_string().into(),
                    ));
                    self.edit.backspace(false);
                    self.changed(cx);
                }
            }
            Key::Char('v') if m.ctrl && !m.alt => {
                cx.request(Request::Paste {
                    target: cx.id,
                    primary: false,
                });
            }
            Key::Insert if m.shift && !m.ctrl => {
                cx.request(Request::Paste {
                    target: cx.id,
                    primary: false,
                });
            }
            Key::Insert if m.ctrl && !m.shift => {
                if self.edit.has_selection() {
                    cx.request(Request::SetClipboard(
                        self.edit.selected_text().to_string().into(),
                    ));
                }
            }
            _ => {
                if m.ctrl || m.alt || m.logo {
                    return false;
                }
                match &k.text {
                    Some(t) if !t.is_empty() && !t.chars().any(char::is_control) => {
                        let t = t.clone();
                        self.insert(cx, &t);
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
    fn measure(&mut self, cx: &mut Cx<'_>, _max_w: Option<f32>) -> (f32, f32) {
        let h = cx.theme.metrics.control_h;
        (h * 6.0, h)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.input);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let inner_px = super::control_frame(cx, &look, cx.px, false);
        self.ensure_layout(cx.text, cx.theme, &look, cx.scale);
        let s = cx.scale;
        let pad = look.pad_x;
        let inner_w = (cx.bounds.w() - 2.0 * pad - self.reserve_right).max(0.0);
        let l = self.layout.as_ref().expect("laid out");
        // Keep the caret visible.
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
        let oy = cx.bounds.y0 + ((cx.bounds.h() - l.height()) / 2.0 * s).round() / s;
        self.origin = (ox, oy);
        let (pxo, pyo) = ((ox * s).round(), (oy * s).round());
        let clip = cx.painter.clip();
        let mut text_px = inner_px;
        text_px.x1 -= crate::geom::px(self.reserve_right, s);
        let text_clip = clip.intersect(&text_px);
        cx.painter.set_clip(text_clip);
        if self.edit.text().is_empty() && self.preedit.is_none() {
            let ph = self.ph_layout.as_ref().expect("laid out");
            cx.painter.text(cx.text, ph, pxo, pyo, look.muted);
        } else {
            cx.painter.text(cx.text, l, pxo, pyo, look.fg);
            // Selection: monochrome inversion — fill, then the same text in
            // selection_text clipped to the highlight.
            if self.edit.has_selection() && self.preedit.is_none() {
                for r in l.selection_rects(self.disp_range(self.edit.selection())) {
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
                        continue;
                    }
                    cx.painter.set_clip(rp);
                    cx.painter.fill(rp, look.selection);
                    cx.painter.text(cx.text, l, pxo, pyo, look.selection_text);
                }
                cx.painter.set_clip(text_clip);
            }
            // Preedit: underline the composed text.
            if let Some((p, _)) = &self.preedit
                && !p.is_empty()
            {
                let c0 = self.edit.caret();
                for r in l.selection_rects(c0..c0 + p.len()) {
                    let y = ((oy + r.y + r.h) * s).round() as i32 - cx.line(1.0);
                    let x0 = ((ox + r.x) * s).round() as i32;
                    let x1 = ((ox + r.x + r.w) * s).round() as i32;
                    cx.painter
                        .fill(PxRect::new(x0, y, x1, y + cx.line(1.0)), look.fg);
                }
            }
        }
        self.caret_rect = Rect::new(ox + caret.x, oy + caret.y, caret.w, caret.h);
        if cx.focused && cx.window_focused && !self.edit.has_selection() {
            let x = ((ox + caret.x) * s).round() as i32;
            let r = PxRect::new(
                x,
                ((oy + caret.y) * s).round() as i32,
                x + cx.line(1.0),
                ((oy + caret.y + caret.h) * s).round() as i32,
            );
            cx.painter.fill(r, look.fg);
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::Key(k) => self.key(cx, k),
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
                self.insert(cx, &t);
                true
            }
            Input::Commit(t) => {
                self.preedit = None;
                let t = t.clone();
                self.insert(cx, &t);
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
        CursorShape::Text
    }

    fn invalidate(&mut self) {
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
        // No input method sees a secret: text-input stays disabled.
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
