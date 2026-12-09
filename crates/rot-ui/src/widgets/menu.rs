//! Menus: the model ([`Menu`], [`MenuItem`]), the keyboard state machine
//! ([`MenuNav`]), the popup panel, the menu bar and context menus.
//!
//! Menus open as popups (see [`crate::popup`]): the bar (or a context
//! area) asks for a popup holding a [`MenuPanel`]; the panel opens submenus
//! as popups of its own and reports the outcome as a [`PopupResult`]. Items
//! carry command ids; a chosen item updates its check/radio state in the
//! owner's model and emits [`Event::Command`], the same event a shortcut
//! bound to that command produces. Accelerator text comes from the window's
//! shortcut registry unless an item sets its own.

use crate::widget::{Constraint, MeasureCx, Measured};
use std::time::{Duration, Instant};

use rot_text::TextLayout;

use crate::geom::{Bounds, PxRect, px, snap};
use crate::popup::{PopupResult, PopupSpec, WidgetPopup};
use crate::shortcut::Shortcuts;
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_RIGHT, Cx, Event, Input, Key, KeyPress, PaintCx, Role, Widget,
};

use super::{text_origin, within};

// ── model ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub enum ItemKind {
    Action,
    /// Toggles; shows a check mark.
    Check,
    /// One of a group (items of the same menu with the same group number);
    /// choosing it unchecks the others.
    Radio(u16),
    Separator,
    Submenu(Menu),
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    /// Text with an optional `&` before the mnemonic letter (`&&` is a
    /// literal ampersand).
    pub label: String,
    /// Command id emitted when chosen.
    pub command: String,
    /// Accelerator text; `None` looks the command up in the shortcut
    /// registry.
    pub accel: Option<String>,
    pub kind: ItemKind,
    pub checked: bool,
    pub enabled: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, command: impl Into<String>) -> MenuItem {
        MenuItem {
            label: label.into(),
            command: command.into(),
            accel: None,
            kind: ItemKind::Action,
            checked: false,
            enabled: true,
        }
    }
    pub fn separator() -> MenuItem {
        MenuItem {
            kind: ItemKind::Separator,
            ..MenuItem::new("", "")
        }
    }
    pub fn submenu(label: impl Into<String>, menu: Menu) -> MenuItem {
        MenuItem {
            kind: ItemKind::Submenu(menu),
            ..MenuItem::new(label, "")
        }
    }
    pub fn accel(mut self, a: impl Into<String>) -> MenuItem {
        self.accel = Some(a.into());
        self
    }
    pub fn checkable(mut self, checked: bool) -> MenuItem {
        self.kind = ItemKind::Check;
        self.checked = checked;
        self
    }
    pub fn radio(mut self, group: u16, checked: bool) -> MenuItem {
        self.kind = ItemKind::Radio(group);
        self.checked = checked;
        self
    }
    pub fn disabled(mut self) -> MenuItem {
        self.enabled = false;
        self
    }
    fn selectable(&self) -> bool {
        self.enabled && self.kind != ItemKind::Separator
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Menu {
    pub items: Vec<MenuItem>,
}

impl Menu {
    pub fn new(items: Vec<MenuItem>) -> Menu {
        Menu { items }
    }

    /// The item at an index path.
    pub fn item(&self, path: &[usize]) -> Option<&MenuItem> {
        let (first, rest) = path.split_first()?;
        let it = self.items.get(*first)?;
        if rest.is_empty() {
            return Some(it);
        }
        match &it.kind {
            ItemKind::Submenu(m) => m.item(rest),
            _ => None,
        }
    }

    /// Apply the effect of choosing the item at `path` (toggle a check,
    /// select a radio) and return its command id.
    pub fn activate(&mut self, path: &[usize]) -> Option<String> {
        let (first, rest) = path.split_first()?;
        if !rest.is_empty() {
            return match &mut self.items.get_mut(*first)?.kind {
                ItemKind::Submenu(m) => m.activate(rest),
                _ => None,
            };
        }
        let kind = self.items.get(*first)?.clone();
        if !kind.selectable() || matches!(kind.kind, ItemKind::Submenu(_)) {
            return None;
        }
        match kind.kind {
            ItemKind::Check => {
                if let Some(it) = self.items.get_mut(*first) {
                    it.checked = !kind.checked;
                }
            }
            ItemKind::Radio(g) => {
                for (i, it) in self.items.iter_mut().enumerate() {
                    if it.kind == ItemKind::Radio(g) {
                        it.checked = i == *first;
                    }
                }
            }
            _ => {}
        }
        Some(kind.command)
    }

    fn each_mut(&mut self, f: &mut impl FnMut(&mut MenuItem)) {
        for it in &mut self.items {
            f(it);
            if let ItemKind::Submenu(m) = &mut it.kind {
                m.each_mut(f);
            }
        }
    }

    /// Set the checked state of every item with this command; true if one
    /// changed.
    pub fn set_checked(&mut self, command: &str, checked: bool) -> bool {
        let mut changed = false;
        self.each_mut(&mut |it| {
            if it.command == command
                && matches!(it.kind, ItemKind::Check | ItemKind::Radio(_))
                && it.checked != checked
            {
                it.checked = checked;
                changed = true;
            }
        });
        changed
    }

    pub fn set_enabled(&mut self, command: &str, enabled: bool) {
        self.each_mut(&mut |it| {
            if it.command == command {
                it.enabled = enabled;
            }
        });
    }

    pub fn is_checked(&self, command: &str) -> Option<bool> {
        for it in &self.items {
            if it.command == command && matches!(it.kind, ItemKind::Check | ItemKind::Radio(_)) {
                return Some(it.checked);
            }
            if let ItemKind::Submenu(m) = &it.kind
                && let Some(c) = m.is_checked(command)
            {
                return Some(c);
            }
        }
        None
    }

    /// A copy with accelerator text filled in from the registry.
    pub fn with_accels(&self, s: &Shortcuts) -> Menu {
        let mut m = self.clone();
        m.each_mut(&mut |it| {
            if it.accel.is_none() && !it.command.is_empty() {
                it.accel = s.chord_for(&it.command);
            }
        });
        m
    }
}

/// Split `"&Open"` into the display text and the mnemonic character with its
/// byte index in the display text.
pub fn split_mnemonic(label: &str) -> (String, Option<(usize, char)>) {
    let mut out = String::new();
    let mut mnemonic = None;
    let mut it = label.chars().peekable();
    while let Some(c) = it.next() {
        if c == '&' {
            match it.peek() {
                Some('&') => {
                    it.next();
                    out.push('&');
                }
                Some(&n) if mnemonic.is_none() => {
                    it.next();
                    mnemonic = Some((out.len(), n));
                    out.push(n);
                }
                _ => {}
            }
        } else {
            out.push(c);
        }
    }
    (out, mnemonic)
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

// ── keyboard state machine ──────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavKey {
    Up,
    Down,
    Home,
    End,
    Left,
    Right,
    Enter,
    Escape,
    Char(char),
}

/// What a key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavOut {
    None,
    /// The highlight moved.
    Moved,
    OpenSub(usize),
    Activate(usize),
    /// Close this level (Esc, Left in a submenu).
    Close,
    /// Left/Right at the top level of a bar menu.
    Navigate(i8),
}

struct NavRow {
    selectable: bool,
    submenu: bool,
    mnemonic: Option<char>,
    initial: Option<char>,
}

/// Highlight and key handling of one menu level, without any drawing.
pub struct MenuNav {
    rows: Vec<NavRow>,
    pub sel: Option<usize>,
    /// A submenu level: Left closes it.
    nested: bool,
    /// Opened from a menu bar: Left/Right move to the neighbouring menu.
    bar: bool,
}

impl MenuNav {
    pub fn new(menu: &Menu, nested: bool, bar: bool) -> MenuNav {
        let rows = menu
            .items
            .iter()
            .map(|i| {
                let (text, m) = split_mnemonic(&i.label);
                NavRow {
                    selectable: i.selectable(),
                    submenu: matches!(i.kind, ItemKind::Submenu(_)),
                    mnemonic: m.map(|(_, c)| lower(c)),
                    initial: text.chars().next().map(lower),
                }
            })
            .collect();
        MenuNav {
            rows,
            sel: None,
            nested,
            bar,
        }
    }

    pub fn select_first(&mut self) {
        self.sel = self.rows.iter().position(|r| r.selectable);
    }

    fn step(&self, forward: bool) -> Option<usize> {
        let n = self.rows.len();
        if n == 0 {
            return None;
        }
        let start = match (self.sel, forward) {
            (Some(s), _) => s,
            (None, true) => n - 1,
            (None, false) => 0,
        };
        (1..=n)
            .map(|d| {
                if forward {
                    (start + d) % n
                } else {
                    (start + n - d % n) % n
                }
            })
            .find(|i| self.rows.get(*i).is_some_and(|r| r.selectable))
    }

    fn enter(&self) -> NavOut {
        match self.sel {
            Some(i) if self.rows.get(i).is_some_and(|r| r.submenu) => NavOut::OpenSub(i),
            Some(i) => NavOut::Activate(i),
            None => NavOut::None,
        }
    }

    pub fn key(&mut self, k: NavKey) -> NavOut {
        match k {
            NavKey::Down | NavKey::Up => match self.step(k == NavKey::Down) {
                Some(i) => {
                    self.sel = Some(i);
                    NavOut::Moved
                }
                None => NavOut::None,
            },
            NavKey::Home => {
                self.select_first();
                NavOut::Moved
            }
            NavKey::End => {
                self.sel = self.rows.iter().rposition(|r| r.selectable);
                NavOut::Moved
            }
            NavKey::Right => match self.sel {
                Some(i) if self.rows.get(i).is_some_and(|r| r.submenu) => NavOut::OpenSub(i),
                _ if self.bar => NavOut::Navigate(1),
                _ => NavOut::None,
            },
            NavKey::Left if self.nested => NavOut::Close,
            NavKey::Left if self.bar => NavOut::Navigate(-1),
            NavKey::Left => NavOut::None,
            NavKey::Enter => self.enter(),
            NavKey::Escape => NavOut::Close,
            NavKey::Char(c) => {
                let c = lower(c);
                let matching = |key: fn(&NavRow) -> Option<char>| -> Vec<usize> {
                    self.rows
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| r.selectable && key(r) == Some(c))
                        .map(|(i, _)| i)
                        .collect()
                };
                let by_mnemonic = matching(|r| r.mnemonic);
                let by_initial = matching(|r| r.initial);
                let (cands, activates) = if by_mnemonic.is_empty() {
                    (by_initial, false)
                } else {
                    (by_mnemonic, true)
                };
                if cands.is_empty() {
                    return NavOut::None;
                }
                // The next candidate after the current one, wrapping.
                let cur = self.sel.unwrap_or(usize::MAX);
                let next = cands
                    .iter()
                    .copied()
                    .find(|i| cur == usize::MAX || *i > cur)
                    .or_else(|| cands.first().copied());
                self.sel = next;
                if activates && cands.len() == 1 {
                    self.enter()
                } else {
                    NavOut::Moved
                }
            }
        }
    }
}

fn nav_key(k: &KeyPress) -> Option<NavKey> {
    if k.mods.ctrl || k.mods.logo {
        return None;
    }
    Some(match k.key {
        Key::Up => NavKey::Up,
        Key::Down => NavKey::Down,
        Key::Home => NavKey::Home,
        Key::End => NavKey::End,
        Key::Left => NavKey::Left,
        Key::Right => NavKey::Right,
        Key::Enter | Key::Space => NavKey::Enter,
        Key::Escape => NavKey::Escape,
        Key::Char(c) if !k.mods.alt => NavKey::Char(c),
        _ => return None,
    })
}

// ── popup panel ─────────────────────────────────────────────────────────

/// Logical height of a separator row.
fn separator_h(sm: f32) -> f32 {
    sm
}

#[derive(Clone, Copy, Default)]
struct RowGeom {
    y0: f32,
    h: f32,
}

type RowText = (TextLayout, Option<TextLayout>);

/// One menu level inside a popup.
pub struct MenuPanel {
    menu: Menu,
    nav: MenuNav,
    rows: Vec<RowGeom>,
    text: Vec<RowText>,
    text_scale: f32,
    mnemonics: Vec<Option<(usize, char)>>,
    /// Row whose submenu popup is open.
    child: Option<usize>,
    check: super::Glyph,
    arrow: super::Glyph,
}

impl MenuPanel {
    /// `nested`: a submenu level; `bar`: opened from a menu bar.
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
            check: super::Glyph::default(),
            arrow: super::Glyph::default(),
        }
    }

    /// Highlight the first item (menus opened with the keyboard).
    pub fn select_first(mut self) -> MenuPanel {
        self.nav.select_first();
        self
    }

    pub fn selected(&self) -> Option<usize> {
        self.nav.sel
    }

    fn ensure_text(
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

    fn row_at(&self, y: f32, top: f32) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| y >= top + r.y0 && y < top + r.y0 + r.h)
    }

    fn row_bounds(&self, i: usize, b: Bounds) -> Bounds {
        let r = self.rows.get(i).copied().unwrap_or_default();
        Bounds::new(b.x0, b.y0 + r.y0, b.x1, b.y0 + r.y0 + r.h)
    }

    /// Is row `i` a selectable item?
    fn selectable(&self, i: usize) -> bool {
        self.menu.items.get(i).is_some_and(MenuItem::selectable)
    }

    /// Is row `i` a submenu?
    fn is_submenu(&self, i: usize) -> bool {
        self.menu
            .items
            .get(i)
            .is_some_and(|it| matches!(it.kind, ItemKind::Submenu(_)))
    }

    fn open_sub(&mut self, cx: &mut Cx<'_>, i: usize) {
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

    fn close_sub(&mut self, cx: &mut Cx<'_>) {
        if self.child.take().is_some() {
            cx.close_child_popups();
        }
    }

    fn apply(&mut self, cx: &mut Cx<'_>, out: NavOut) {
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

/// Edge length of the check/radio indicator for a control height.
fn indicator(control_h: f32) -> f32 {
    (control_h * 0.55).round()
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
        let ind = indicator(m.control_h);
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
        let ind = px(indicator(m.control_h), s);
        let gap = px(m.xs, s);
        let arrow_w = px(indicator(m.control_h) / 2.0, s);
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
            // Indicator column.
            let ibox = PxRect::new(
                rp.x0 + pad,
                rp.y0 + (rp.h() - ind) / 2,
                rp.x0 + pad + ind,
                rp.y0 + (rp.h() - ind) / 2 + ind,
            );
            match it.kind {
                ItemKind::Check if it.checked => {
                    let sw = (s * 1.6).max(1.5);
                    self.check
                        .draw(cx.painter, ibox, fg, Some(sw), super::check_mark);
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
            // Label with mnemonic underline.
            let (lt, at) = text;
            let lx = rp.x0 + pad + ind + gap;
            let (tx, ty) = text_origin(within(rp, s), rp, lx - rp.x0, lt, s);
            cx.painter.text(cx.text, lt, tx, ty, fg);
            if let Some((idx, mc)) = *mnemonic {
                let a = lt.caret(idx);
                let b = lt.caret(idx + mc.len_utf8());
                let (x0, x1) = (super::at_px(tx, a.x, s), super::at_px(tx, b.x, s));
                let uy = super::at_px(ty, lt.first_baseline(), s) + 1;
                cx.painter
                    .fill(PxRect::new(x0, uy, x1.max(x0 + 1), uy + cx.line(1.0)), fg);
            }
            // Accelerator, right-aligned; submenu arrow.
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
                // A menu is modal: it uses every key.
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

// ── menu bar ────────────────────────────────────────────────────────────

/// A click on the bar title within this time after its menu was dismissed
/// by the compositor is the same click: it closes the menu instead of
/// reopening it.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

/// The row of menu titles. Opens menus on click, F10 and Alt+mnemonic;
/// moves between menus with Left/Right and by hovering while one is open.
pub struct MenuBar {
    menus: Vec<(String, Menu)>,
    hover: Option<usize>,
    open: Option<usize>,
    dismissed: Option<(usize, Instant)>,
    text: Vec<TextLayout>,
    text_scale: f32,
    /// Title x extents, logical, relative to the bar.
    spans: Vec<(f32, f32)>,
}

impl MenuBar {
    pub fn new(menus: Vec<(String, Menu)>) -> MenuBar {
        MenuBar {
            menus,
            hover: None,
            open: None,
            dismissed: None,
            text: Vec::new(),
            text_scale: 0.0,
            spans: Vec::new(),
        }
    }

    pub fn menu_mut(&mut self, i: usize) -> Option<&mut Menu> {
        self.menus.get_mut(i).map(|m| &mut m.1)
    }

    /// Menu titles (with their `&` mnemonics).
    pub fn titles(&self) -> impl Iterator<Item = &str> {
        self.menus.iter().map(|(t, _)| t.as_str())
    }

    /// Set the checked state of the items with this command; true if one
    /// changed.
    pub fn set_checked(&mut self, command: &str, checked: bool) -> bool {
        let mut changed = false;
        for (_, m) in &mut self.menus {
            changed |= m.set_checked(command, checked);
        }
        changed
    }

    pub fn is_checked(&self, command: &str) -> Option<bool> {
        self.menus.iter().find_map(|(_, m)| m.is_checked(command))
    }

    pub fn set_enabled(&mut self, command: &str, enabled: bool) {
        for (_, m) in &mut self.menus {
            m.set_enabled(command, enabled);
        }
    }

    /// Index of the menu open now.
    pub fn open_menu(&self) -> Option<usize> {
        self.open
    }

    fn ensure_text(&mut self, ts: &mut rot_text::TextSystem, theme: &crate::Theme, scale: f32) {
        if self.text_scale == scale && self.text.len() == self.menus.len() {
            return;
        }
        let st = theme.text_style(&theme.window);
        self.text = self
            .menus
            .iter()
            .map(|(t, _)| ts.layout(&split_mnemonic(t).0, st, None, scale))
            .collect();
        self.text_scale = scale;
    }

    fn title_at(&self, x: f32, bx0: f32) -> Option<usize> {
        self.spans
            .iter()
            .position(|(a, b)| x >= bx0 + a && x < bx0 + b)
    }

    fn open_menu_at(&mut self, cx: &mut Cx<'_>, i: usize, keyboard: bool) {
        let Some((_, menu)) = self.menus.get(i) else {
            return;
        };
        let Some((a, b)) = self.spans.get(i).copied() else {
            return;
        };
        let anchor = Bounds::new(
            cx.bounds.x0 + a,
            cx.bounds.y0,
            cx.bounds.x0 + b,
            cx.bounds.y1,
        );
        let mut panel = MenuPanel::new(menu.with_accels(cx.shortcuts), false, true);
        if keyboard {
            panel = panel.select_first();
        }
        self.open = Some(i);
        self.hover = Some(i);
        cx.open_popup(PopupSpec::below(anchor, WidgetPopup::boxed(panel)));
        cx.repaint();
    }

    fn mnemonic_menu(&self, c: char) -> Option<usize> {
        self.menus.iter().position(|(t, _)| {
            split_mnemonic(t)
                .1
                .is_some_and(|(_, m)| lower(m) == lower(c))
        })
    }
}

impl Widget for MenuBar {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        self.ensure_text(cx.text, cx.theme, cx.scale);
        let pad = cx.theme.menu.pad_x;
        let mut x = 0.0;
        self.spans.clear();
        for t in &self.text {
            let w = t.width().ceil() + 2.0 * pad;
            self.spans.push((x, x + w));
            x += w;
        }
        Measured::from((x, cx.theme.metrics.control_h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.window);
        let menu = cx.look(&cx.theme.menu);
        let s = cx.scale;
        self.ensure_text(cx.text, cx.theme, s);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let pad = px(menu.pad_x, s);
        let clip = cx.painter.clip();
        for (i, ((title, _), t)) in self.menus.iter().zip(&self.text).enumerate() {
            let Some((a, b)) = self.spans.get(i).copied() else {
                break;
            };
            let r = snap(
                Bounds::new(
                    cx.bounds.x0 + a,
                    cx.bounds.y0,
                    cx.bounds.x0 + b,
                    cx.bounds.y1,
                ),
                s,
            );
            let lit = self.open == Some(i) || (self.hover == Some(i) && self.open.is_none());
            if lit {
                cx.painter.fill(r, menu.selection);
            }
            let fg = if lit { menu.selection_text } else { look.fg };
            let (tx, ty) = text_origin(within(r, s), r, pad, t, s);
            cx.painter.set_clip(clip.intersect(&r));
            cx.painter.text(cx.text, t, tx, ty, fg);
            if let Some((idx, mc)) = split_mnemonic(title).1 {
                let ca = t.caret(idx);
                let cb = t.caret(idx + mc.len_utf8());
                let x0 = super::at_px(tx, ca.x, s);
                let x1 = super::at_px(tx, cb.x, s);
                let uy = super::at_px(ty, t.first_baseline(), s) + 1;
                cx.painter
                    .fill(PxRect::new(x0, uy, x1.max(x0 + 1), uy + cx.line(1.0)), fg);
            }
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerMove { x, .. } => {
                let h = self.title_at(*x, cx.bounds.x0);
                if h != self.hover {
                    self.hover = h;
                    cx.repaint();
                    if let (Some(i), Some(o)) = (h, self.open)
                        && i != o
                    {
                        self.open_menu_at(cx, i, false);
                    }
                }
                false
            }
            Input::PointerLeave => {
                if self.hover.is_some() && self.open.is_none() {
                    self.hover = None;
                    cx.repaint();
                }
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                ..
            } => {
                let Some(i) = self.title_at(*x, cx.bounds.x0) else {
                    return true;
                };
                let just_dismissed = self
                    .dismissed
                    .is_some_and(|(d, t)| d == i && t.elapsed() < REOPEN_GUARD);
                if self.open == Some(i) || just_dismissed {
                    self.open = None;
                    self.dismissed = None;
                    cx.close_child_popups();
                    cx.repaint();
                } else {
                    self.open_menu_at(cx, i, false);
                }
                true
            }
            Input::Popup(r) => {
                let open = self.open.take();
                cx.repaint();
                match (r, open) {
                    (PopupResult::Chosen(path), Some(i)) => {
                        if let Some(cmd) = self.menus.get_mut(i).and_then(|m| m.1.activate(path)) {
                            cx.emit(Event::Command(cmd));
                        }
                    }
                    (PopupResult::Navigate(d), Some(i)) if !self.menus.is_empty() => {
                        let n = self.menus.len() as isize;
                        let j = (i as isize + isize::from(*d)).rem_euclid(n) as usize;
                        self.open_menu_at(cx, j, true);
                    }
                    (PopupResult::Dismissed, Some(i)) => {
                        self.dismissed = Some((i, Instant::now()));
                    }
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    fn wants_global_keys(&self) -> bool {
        true
    }

    fn global_key(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        if self.menus.is_empty() || k.mods.ctrl || k.mods.logo {
            return false;
        }
        let target = match k.key {
            Key::F(10) if !k.mods.alt && !k.mods.shift => Some(0),
            Key::Char(c) if k.mods.alt && !k.mods.shift => self.mnemonic_menu(c),
            _ => None,
        };
        match target {
            Some(i) => {
                self.open_menu_at(cx, i, true);
                true
            }
            None => false,
        }
    }

    fn invalidate(&mut self) {
        self.text.clear();
        self.text_scale = 0.0;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::MenuBar,
            items: self
                .menus
                .iter()
                .enumerate()
                .map(|(i, (t, _))| (split_mnemonic(t).0, self.open == Some(i), Bounds::default()))
                .collect(),
            ..Access::default()
        }
    }
}

// ── context menu ────────────────────────────────────────────────────────

/// A transparent container that opens a menu on right click, the Menu key
/// or Shift+F10 anywhere inside it. Children are laid out as in a plain
/// container (`Layout` of its node).
pub struct ContextMenu {
    menu: Menu,
    pointer: Option<(f32, f32)>,
}

impl ContextMenu {
    pub fn new(menu: Menu) -> ContextMenu {
        ContextMenu {
            menu,
            pointer: None,
        }
    }

    pub fn menu_mut(&mut self) -> &mut Menu {
        &mut self.menu
    }

    pub fn set_checked(&mut self, command: &str, checked: bool) -> bool {
        self.menu.set_checked(command, checked)
    }

    fn open_at(&mut self, cx: &mut Cx<'_>, x: f32, y: f32, keyboard: bool) {
        let mut panel = MenuPanel::new(self.menu.with_accels(cx.shortcuts), false, false);
        if keyboard {
            panel = panel.select_first();
        }
        cx.open_popup(PopupSpec::at_point(x, y, WidgetPopup::boxed(panel)));
    }
}

impl Widget for ContextMenu {
    fn paint(&mut self, _cx: &mut PaintCx<'_, '_>) {}

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerMove { x, y } => {
                self.pointer = Some((*x, *y));
                false
            }
            Input::Press {
                button: BUTTON_RIGHT,
                x,
                y,
                ..
            } => {
                self.open_at(cx, *x, *y, false);
                true
            }
            Input::Key(k)
                if (k.key == Key::Menu && k.mods == Default::default())
                    || (k.key == Key::F(10) && k.mods.shift && !k.mods.ctrl && !k.mods.alt) =>
            {
                let b = cx.bounds;
                let (x, y) = match self.pointer {
                    Some((x, y)) if b.contains(x, y) => (x, y),
                    _ => (b.x0 + 8.0, b.y0 + 8.0),
                };
                self.open_at(cx, x, y, true);
                true
            }
            Input::Popup(PopupResult::Chosen(path)) => {
                if let Some(cmd) = self.menu.activate(path) {
                    cx.emit(Event::Command(cmd));
                }
                true
            }
            Input::Popup(_) => true,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Menu {
        Menu::new(vec![
            MenuItem::new("&New", "file.new").accel("Ctrl+N"),
            MenuItem::new("&Open…", "file.open"),
            MenuItem::separator(),
            MenuItem::new("Save", "file.save").disabled(),
            MenuItem::submenu(
                "&Recent",
                Menu::new(vec![
                    MenuItem::new("one", "r.1"),
                    MenuItem::new("two", "r.2"),
                ]),
            ),
            MenuItem::new("Quit", "file.quit"),
        ])
    }

    #[test]
    fn mnemonics_split_out_of_labels() {
        assert_eq!(split_mnemonic("&File"), ("File".into(), Some((0, 'F'))));
        assert_eq!(split_mnemonic("Sa&ve"), ("Save".into(), Some((2, 'v'))));
        assert_eq!(split_mnemonic("A && B"), ("A & B".into(), None));
        assert_eq!(split_mnemonic("Plain"), ("Plain".into(), None));
        assert_eq!(split_mnemonic("&&&X"), ("&X".into(), Some((1, 'X'))));
    }

    #[test]
    fn arrows_skip_separators_and_disabled_items_and_wrap() {
        let mut n = MenuNav::new(&sample(), false, false);
        assert_eq!(n.key(NavKey::Down), NavOut::Moved);
        assert_eq!(n.sel, Some(0));
        n.key(NavKey::Down);
        assert_eq!(n.sel, Some(1));
        n.key(NavKey::Down);
        assert_eq!(n.sel, Some(4), "separator and disabled Save skipped");
        n.key(NavKey::Down);
        n.key(NavKey::Down);
        assert_eq!(n.sel, Some(0), "wraps");
        n.key(NavKey::Up);
        assert_eq!(n.sel, Some(5), "wraps backwards");
        n.key(NavKey::Home);
        assert_eq!(n.sel, Some(0));
        n.key(NavKey::End);
        assert_eq!(n.sel, Some(5));
    }

    #[test]
    fn enter_activates_or_opens_submenus() {
        let mut n = MenuNav::new(&sample(), false, false);
        assert_eq!(n.key(NavKey::Enter), NavOut::None, "nothing highlighted");
        n.select_first();
        assert_eq!(n.key(NavKey::Enter), NavOut::Activate(0));
        n.sel = Some(4);
        assert_eq!(n.key(NavKey::Enter), NavOut::OpenSub(4));
        assert_eq!(n.key(NavKey::Right), NavOut::OpenSub(4));
        n.sel = Some(1);
        assert_eq!(n.key(NavKey::Right), NavOut::None, "not in a bar");
    }

    #[test]
    fn escape_and_left_close_one_level() {
        let mut top = MenuNav::new(&sample(), false, false);
        assert_eq!(top.key(NavKey::Escape), NavOut::Close);
        assert_eq!(top.key(NavKey::Left), NavOut::None);
        let mut sub = MenuNav::new(&sample(), true, false);
        assert_eq!(sub.key(NavKey::Left), NavOut::Close);
        let mut bar = MenuNav::new(&sample(), false, true);
        assert_eq!(bar.key(NavKey::Left), NavOut::Navigate(-1));
        assert_eq!(bar.key(NavKey::Right), NavOut::Navigate(1));
        bar.sel = Some(4);
        assert_eq!(bar.key(NavKey::Right), NavOut::OpenSub(4), "submenu first");
    }

    #[test]
    fn typing_selects_by_first_letter_and_mnemonics_activate() {
        let m = Menu::new(vec![
            MenuItem::new("Alpha", "a"),
            MenuItem::new("Beta", "b"),
            MenuItem::new("Apple", "p"),
            MenuItem::new("Gamma", "g"),
        ]);
        let mut n = MenuNav::new(&m, false, false);
        assert_eq!(n.key(NavKey::Char('a')), NavOut::Moved);
        assert_eq!(n.sel, Some(0));
        n.key(NavKey::Char('A'));
        assert_eq!(n.sel, Some(2), "next item with that letter");
        n.key(NavKey::Char('a'));
        assert_eq!(n.sel, Some(0), "wraps");
        assert_eq!(n.key(NavKey::Char('z')), NavOut::None);
        assert_eq!(n.sel, Some(0));
        // A unique mnemonic activates; initials alone never do.
        let mut s = MenuNav::new(&sample(), false, false);
        assert_eq!(s.key(NavKey::Char('o')), NavOut::Activate(1));
        assert_eq!(s.key(NavKey::Char('r')), NavOut::OpenSub(4));
        let mut s = MenuNav::new(&sample(), false, false);
        assert_eq!(s.key(NavKey::Char('q')), NavOut::Moved);
        assert_eq!(s.sel, Some(5));
    }

    #[test]
    fn activation_toggles_checks_and_selects_radios() {
        let mut m = Menu::new(vec![
            MenuItem::new("Grid", "view.grid").checkable(false),
            MenuItem::new("Small", "view.small").radio(1, true),
            MenuItem::new("Large", "view.large").radio(1, false),
            MenuItem::new("Other group", "view.x").radio(2, true),
            MenuItem::new("Off", "view.off").disabled().checkable(false),
        ]);
        assert_eq!(m.activate(&[0]).as_deref(), Some("view.grid"));
        assert_eq!(m.is_checked("view.grid"), Some(true));
        m.activate(&[0]);
        assert_eq!(m.is_checked("view.grid"), Some(false));
        assert_eq!(m.activate(&[2]).as_deref(), Some("view.large"));
        assert_eq!(m.is_checked("view.large"), Some(true));
        assert_eq!(m.is_checked("view.small"), Some(false));
        assert_eq!(m.is_checked("view.x"), Some(true), "other group untouched");
        assert_eq!(m.activate(&[4]), None, "disabled does nothing");
        assert_eq!(m.is_checked("view.off"), Some(false));
        assert_eq!(m.activate(&[9]), None);
    }

    #[test]
    fn nested_paths_and_accelerators_resolve() {
        let mut m = sample();
        assert_eq!(m.item(&[4, 1]).unwrap().command, "r.2");
        assert_eq!(m.activate(&[4, 0]).as_deref(), Some("r.1"));
        assert_eq!(m.activate(&[4]), None, "a submenu is not a command");
        let mut sc = Shortcuts::default();
        sc.bind("file.open", "Ctrl+O", crate::shortcut::Scope::Global)
            .unwrap();
        sc.bind("file.new", "Ctrl+Shift+N", crate::shortcut::Scope::Global)
            .unwrap();
        let r = m.with_accels(&sc);
        assert_eq!(r.items[1].accel.as_deref(), Some("Ctrl+O"));
        assert_eq!(
            r.items[0].accel.as_deref(),
            Some("Ctrl+N"),
            "explicit text wins"
        );
        assert_eq!(r.items[5].accel, None);
    }
}
