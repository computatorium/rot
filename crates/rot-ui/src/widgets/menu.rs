use crate::widget::{Avail, Constraint, MeasureCx, Measured};
use std::time::{Duration, Instant};

use rot_text::TextLayout;

use crate::geom::{Bounds, PxRect, px, snap};
use crate::popup::{PopupResult, PopupSpec, WidgetPopup};
use crate::shortcut::Shortcuts;
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_RIGHT, Cx, Event, Input, Key, KeyPress, PaintCx, Role, Widget,
};

use super::{text_origin, within};

#[derive(Clone, Debug, PartialEq)]
pub enum ItemKind {
    Action,

    Check,

    Radio(u16),
    Separator,
    Submenu(Menu),
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub label: String,

    pub command: String,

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
    pub fn submenu_id(label: impl Into<String>, id: impl Into<String>, menu: Menu) -> MenuItem {
        MenuItem {
            kind: ItemKind::Submenu(menu),
            ..MenuItem::new(label, id)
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

    pub fn set_enabled(&mut self, command: &str, enabled: bool) -> bool {
        let mut changed = false;
        self.each_mut(&mut |it| {
            if it.command == command && it.enabled != enabled {
                it.enabled = enabled;
                changed = true;
            }
        });
        changed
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

    pub fn set_submenu(&mut self, command: &str, menu: Menu) -> bool {
        let mut changed = false;
        self.each_mut(&mut |it| {
            if it.command == command && matches!(it.kind, ItemKind::Submenu(_)) {
                it.kind = ItemKind::Submenu(menu.clone());
                changed = true;
            }
        });
        changed
    }

    pub fn auto_mnemonics(&mut self) {
        let mut labels: Vec<&mut String> = self
            .items
            .iter_mut()
            .filter(|i| i.kind != ItemKind::Separator)
            .map(|i| &mut i.label)
            .collect();
        assign_mnemonics(&mut labels);
        for it in &mut self.items {
            if let ItemKind::Submenu(m) = &mut it.kind
                && it.command.is_empty()
            {
                m.auto_mnemonics();
            }
        }
    }

    pub fn sections(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for it in &self.items {
            match &it.kind {
                ItemKind::Separator => {}
                ItemKind::Submenu(m) => out.extend(m.sections()),
                _ if !it.command.is_empty() => {
                    out.push((split_mnemonic(&it.label).0, it.command.clone()));
                }
                _ => {}
            }
        }
        out
    }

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

pub fn assign_mnemonics(labels: &mut [&mut String]) {
    let mut used: Vec<char> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for (n, label) in labels.iter_mut().enumerate() {
        let (plain, mark) = split_mnemonic(label);
        match mark.map(|(_, c)| lower(c)) {
            Some(c) if !used.contains(&c) => used.push(c),
            _ => {
                **label = plain.replace('&', "&&");
                open.push(n);
            }
        }
    }
    for n in open {
        let Some(label) = labels.get_mut(n) else {
            continue;
        };
        let plain = split_mnemonic(label).0;
        let starts = plain
            .char_indices()
            .filter(|(i, c)| {
                c.is_alphanumeric()
                    && plain
                        .get(..*i)
                        .and_then(|h| h.chars().next_back())
                        .is_none_or(|p| !p.is_alphanumeric())
            })
            .map(|(i, _)| i);
        let any = plain
            .char_indices()
            .filter(|(_, c)| c.is_alphanumeric())
            .map(|(i, _)| i);
        let pick = starts.chain(any).find(|i| {
            plain
                .get(*i..)
                .and_then(|t| t.chars().next())
                .is_some_and(|c| !used.contains(&lower(c)))
        });
        let Some(at) = pick else { continue };
        if let Some(c) = plain.get(at..).and_then(|t| t.chars().next()) {
            used.push(lower(c));
        }
        let head = plain.get(..at).unwrap_or("").replace('&', "&&");
        let tail = plain.get(at..).unwrap_or("").replace('&', "&&");
        **label = format!("{head}&{tail}");
    }
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavOut {
    None,

    Moved,
    OpenSub(usize),
    Activate(usize),

    Close,

    Navigate(i8),
}

struct NavRow {
    selectable: bool,
    submenu: bool,
    mnemonic: Option<char>,
    initial: Option<char>,
}

pub struct MenuNav {
    rows: Vec<NavRow>,
    pub sel: Option<usize>,

    nested: bool,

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

    pub fn select_first(&mut self) -> bool {
        let first = self.rows.iter().position(|r| r.selectable);
        std::mem::replace(&mut self.sel, first) != first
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

fn separator_h(sm: f32) -> f32 {
    sm
}

#[derive(Clone, Copy, Default)]
struct RowGeom {
    y0: f32,
    h: f32,
}

type RowText = (TextLayout, Option<TextLayout>);

pub struct MenuPanel {
    menu: Menu,
    nav: MenuNav,
    rows: Vec<RowGeom>,
    text: Vec<RowText>,
    text_scale: f32,
    mnemonics: Vec<Option<(usize, char)>>,

    child: Option<usize>,
    check: super::Glyph,
    arrow: super::Glyph,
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
            check: super::Glyph::default(),
            arrow: super::Glyph::default(),
        }
    }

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

    fn selectable(&self, i: usize) -> bool {
        self.menu.items.get(i).is_some_and(MenuItem::selectable)
    }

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
                    let sw = super::tick_stroke(cx);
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

const REOPEN_GUARD: Duration = Duration::from_millis(250);

pub struct MenuBar {
    menus: Vec<(String, Menu)>,
    ranks: Vec<usize>,
    parked: Vec<(usize, (String, Menu))>,
    hover: Option<usize>,
    open: Option<usize>,
    dismissed: Option<(usize, Instant)>,
    text: Vec<TextLayout>,
    more: Option<TextLayout>,
    text_scale: f32,

    spans: Vec<(f32, f32)>,
    shown: usize,
}

const MORE_TITLE: &str = "\u{bb}";

impl MenuBar {
    pub fn new(menus: Vec<(String, Menu)>) -> MenuBar {
        MenuBar {
            ranks: (0..menus.len()).collect(),
            parked: Vec::new(),
            menus,
            hover: None,
            open: None,
            dismissed: None,
            text: Vec::new(),
            more: None,
            text_scale: 0.0,
            spans: Vec::new(),
            shown: 0,
        }
    }

    pub fn menu_mut(&mut self, i: usize) -> Option<&mut Menu> {
        self.menus.get_mut(i).map(|m| &mut m.1)
    }

    pub fn titles(&self) -> impl Iterator<Item = &str> {
        self.menus.iter().map(|(t, _)| t.as_str())
    }

    fn all_mut(&mut self) -> impl Iterator<Item = &mut (String, Menu)> {
        self.menus
            .iter_mut()
            .chain(self.parked.iter_mut().map(|(_, m)| m))
    }

    pub fn auto_mnemonics(&mut self) {
        let mut titles: Vec<&mut String> = self.all_mut().map(|(t, _)| t).collect();
        assign_mnemonics(&mut titles);
        for (_, m) in self.all_mut() {
            m.auto_mnemonics();
        }
    }

    pub fn set_menu_visible(&mut self, title: &str, visible: bool) -> bool {
        let named = |t: &String| split_mnemonic(t).0 == title;
        if visible {
            let Some(p) = self.parked.iter().position(|(_, (t, _))| named(t)) else {
                return false;
            };
            let (rank, entry) = self.parked.remove(p);
            let at = self.ranks.iter().filter(|r| **r < rank).count();
            self.menus.insert(at, entry);
            self.ranks.insert(at, rank);
        } else {
            let Some(p) = self.menus.iter().position(|(t, _)| named(t)) else {
                return false;
            };
            let entry = self.menus.remove(p);
            self.parked.push((self.ranks.remove(p), entry));
        }
        self.hover = None;
        self.open = None;
        self.dismissed = None;
        self.text.clear();
        self.spans.clear();
        self.shown = self.menus.len();
        true
    }

    pub fn set_submenu(&mut self, command: &str, menu: &Menu) -> bool {
        let mut changed = false;
        for (_, m) in self.all_mut() {
            changed |= m.set_submenu(command, menu.clone());
        }
        changed
    }

    pub fn sections(&self) -> Vec<(String, Vec<(String, String)>)> {
        self.menus
            .iter()
            .map(|(t, m)| (split_mnemonic(t).0, m.sections()))
            .filter(|(_, items)| !items.is_empty())
            .collect()
    }

    pub fn set_checked(&mut self, command: &str, checked: bool) -> bool {
        let mut changed = false;
        for (_, m) in self.all_mut() {
            changed |= m.set_checked(command, checked);
        }
        changed
    }

    pub fn is_checked(&self, command: &str) -> Option<bool> {
        self.menus
            .iter()
            .chain(self.parked.iter().map(|(_, m)| m))
            .find_map(|(_, m)| m.is_checked(command))
    }

    pub fn set_enabled(&mut self, command: &str, enabled: bool) -> bool {
        let mut changed = false;
        for (_, m) in self.all_mut() {
            changed |= m.set_enabled(command, enabled);
        }
        changed
    }

    pub fn open_menu(&self) -> Option<usize> {
        self.open
    }

    fn ensure_text(&mut self, ts: &mut rot_text::TextSystem, theme: &crate::Theme, scale: f32) {
        if self.text_scale == scale && self.text.len() == self.menus.len() && self.more.is_some() {
            return;
        }
        let st = theme.text_style(&theme.window);
        self.text = self
            .menus
            .iter()
            .map(|(t, _)| ts.layout(&split_mnemonic(t).0, st, None, scale))
            .collect();
        self.more = Some(ts.layout(MORE_TITLE, st, None, scale));
        self.text_scale = scale;
    }

    fn more_width(&self, pad: f32) -> f32 {
        self.more.as_ref().map_or(0.0, |t| t.width().ceil()) + 2.0 * pad
    }

    fn natural_width(&self, pad: f32) -> f32 {
        self.text.iter().map(|t| t.width().ceil() + 2.0 * pad).sum()
    }

    fn fit(&mut self, width: f32, pad: f32) {
        self.spans.clear();
        let more = self.more_width(pad);
        let overflow = self.natural_width(pad) > width;
        let limit = if overflow { width - more } else { width };
        let mut x = 0.0;
        self.shown = 0;
        for t in &self.text {
            let w = t.width().ceil() + 2.0 * pad;
            if x + w > limit && overflow {
                break;
            }
            self.spans.push((x, x + w));
            x += w;
            self.shown += 1;
        }
        if overflow {
            self.spans.push((x, x + more));
        }
    }

    fn overflowing(&self) -> bool {
        self.shown < self.menus.len()
    }

    fn entry_menu(&self, i: usize) -> Option<Menu> {
        if i < self.shown {
            return self.menus.get(i).map(|m| m.1.clone());
        }
        let hidden = self.menus.get(self.shown..)?;
        Some(Menu::new(
            hidden
                .iter()
                .map(|(t, m)| MenuItem::submenu(t.clone(), m.clone()))
                .collect(),
        ))
    }

    fn title_at(&self, x: f32, bx0: f32) -> Option<usize> {
        self.spans
            .iter()
            .position(|(a, b)| x >= bx0 + a && x < bx0 + b)
    }

    fn open_menu_at(&mut self, cx: &mut Cx<'_>, i: usize, keyboard: bool) {
        let Some(menu) = self.entry_menu(i) else {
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

    fn chosen(&mut self, open: usize, path: &[usize]) -> Option<String> {
        if open < self.shown {
            return self.menus.get_mut(open)?.1.activate(path);
        }
        let (first, rest) = path.split_first()?;
        self.menus.get_mut(self.shown + *first)?.1.activate(rest)
    }

    fn mnemonic_menu(&self, c: char) -> Option<usize> {
        self.menus
            .iter()
            .position(|(t, _)| {
                split_mnemonic(t)
                    .1
                    .is_some_and(|(_, m)| lower(m) == lower(c))
            })
            .map(|i| i.min(self.shown))
    }

    fn entries(&self) -> usize {
        self.shown + usize::from(self.overflowing())
    }
}

impl Widget for MenuBar {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        self.ensure_text(cx.text, cx.theme, cx.scale);
        let pad = cx.look(&cx.theme.menu).pad_x;
        let w = match c.width {
            Avail::MinContent => self.more_width(pad),
            _ => self.natural_width(pad),
        };
        Measured::from((w, cx.theme.metrics.control_h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.window);
        let menu = cx.look(&cx.theme.menu);
        let s = cx.scale;
        self.ensure_text(cx.text, cx.theme, s);
        self.fit(cx.bounds.w(), menu.pad_x);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let pad = px(menu.pad_x, s);
        let clip = cx.painter.clip();
        for i in 0..self.spans.len() {
            let Some((a, b)) = self.spans.get(i).copied() else {
                break;
            };
            let title = self.menus.get(i).filter(|_| i < self.shown).map(|m| &m.0);
            let Some(t) = self
                .text
                .get(i)
                .filter(|_| title.is_some())
                .or(self.more.as_ref())
            else {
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
            cx.painter.set_clip(clip);
            if lit {
                cx.painter.fill(r, menu.selection);
            }
            let fg = if lit { menu.selection_text } else { look.fg };
            let (tx, ty) = text_origin(within(r, s), r, pad, t, s);
            cx.painter.set_clip(clip.intersect(&r));
            cx.painter.text(cx.text, t, tx, ty, fg);
            if let Some(title) = title
                && let Some((idx, mc)) = split_mnemonic(title).1
            {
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
        let pad = cx.look(&cx.theme.menu).pad_x;
        self.ensure_text(cx.text, cx.theme, cx.scale);
        self.fit(cx.bounds.w(), pad);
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
                self.hover = None;
                cx.repaint();
                match (r, open) {
                    (PopupResult::Chosen(path), Some(i)) => {
                        if let Some(cmd) = self.chosen(i, path) {
                            cx.emit(Event::Command(cmd));
                        }
                    }
                    (PopupResult::Navigate(d), Some(i)) if self.entries() > 0 => {
                        let n = self.entries() as isize;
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
        let pad = cx.look(&cx.theme.menu).pad_x;
        self.ensure_text(cx.text, cx.theme, cx.scale);
        self.fit(cx.bounds.w(), pad);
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
        self.more = None;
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
                    _ => {
                        let inset = cx.theme.metrics.sm;
                        (b.x0 + inset, b.y0 + inset)
                    }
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
