use super::*;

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

pub(super) const MORE_TITLE: &str = "\u{bb}";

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

    pub(super) fn all_mut(&mut self) -> impl Iterator<Item = &mut (String, Menu)> {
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

    pub(super) fn ensure_text(
        &mut self,
        ts: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        scale: f32,
    ) {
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

    pub(super) fn more_width(&self, pad: f32) -> f32 {
        self.more.as_ref().map_or(0.0, |t| t.width().ceil()) + 2.0 * pad
    }

    pub(super) fn natural_width(&self, pad: f32) -> f32 {
        self.text.iter().map(|t| t.width().ceil() + 2.0 * pad).sum()
    }

    pub(super) fn fit(&mut self, width: f32, pad: f32) {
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

    pub(super) fn overflowing(&self) -> bool {
        self.shown < self.menus.len()
    }

    pub(super) fn entry_menu(&self, i: usize) -> Option<Menu> {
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

    pub(super) fn title_at(&self, x: f32, bx0: f32) -> Option<usize> {
        self.spans
            .iter()
            .position(|(a, b)| x >= bx0 + a && x < bx0 + b)
    }

    pub(super) fn open_menu_at(&mut self, cx: &mut Cx<'_>, i: usize, keyboard: bool) {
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

    pub(super) fn chosen(&mut self, open: usize, path: &[usize]) -> Option<String> {
        if open < self.shown {
            return self.menus.get_mut(open)?.1.activate(path);
        }
        let (first, rest) = path.split_first()?;
        self.menus.get_mut(self.shown + *first)?.1.activate(rest)
    }

    pub(super) fn mnemonic_menu(&self, c: char) -> Option<usize> {
        self.menus
            .iter()
            .position(|(t, _)| {
                split_mnemonic(t)
                    .1
                    .is_some_and(|(_, m)| lower(m) == lower(c))
            })
            .map(|i| i.min(self.shown))
    }

    pub(super) fn entries(&self) -> usize {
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
                let x0 = crate::widgets::at_px(tx, ca.x, s);
                let x1 = crate::widgets::at_px(tx, cb.x, s);
                let ul = cx.line(cx.theme.metrics.border);
                let uy = crate::widgets::at_px(ty, t.first_baseline(), s) + ul;
                cx.painter
                    .fill(PxRect::new(x0, uy, x1.max(x0 + 1), uy + ul), fg);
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
