use crate::geom::{Bounds, PxRect, snap};
use crate::popup::{PopupResult, PopupSpec, WidgetPopup};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, PaintCx, Role, Widget};
use crate::widget::{Constraint, MeasureCx, Measured};

use super::{Menu, MenuItem, MenuPanel, TextCache, text_origin};

/// Paint a flat tool button: nothing until hovered (raised bevel on
/// `bg_hover`), recessed on `bg_pressed` while pressed or checked.
/// Returns the inside.
pub(crate) fn flat_button(
    cx: &mut PaintCx<'_, '_>,
    look: &crate::Look,
    r: PxRect,
    hover: bool,
    down: bool,
) -> PxRect {
    let bw = cx.line(cx.theme.metrics.bevel);
    if down {
        if let Some(bg) = look.bg_pressed {
            cx.painter.fill(r, bg);
        }
        cx.painter
            .bevel(r, bw, false, look.bevel_light, look.bevel_dark);
    } else if hover {
        if let Some(bg) = look.bg_hover {
            cx.painter.fill(r, bg);
        }
        cx.painter
            .bevel(r, bw, true, look.bevel_light, look.bevel_dark);
    }
    r.inset(bw)
}

/// Text for menus built from labels: `&` is literal there.
pub(crate) fn menu_label(s: &str) -> String {
    s.replace('&', "&&")
}

/// One toolbar entry. The app builds the list (usually from its config)
/// and gets [`Event::Command`] with `command` when it is clicked.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolItem {
    pub command: String,
    pub label: String,
    /// Icon name. Icons are drawn once an icon resolver is set on the
    /// toolkit; until then (and when the name does not resolve) the label
    /// is the defined fallback.
    pub icon: Option<String>,
    pub tooltip: Option<String>,
    /// A toggle: clicking flips `checked` (drawn recessed) before the
    /// command is emitted.
    pub toggle: bool,
    pub checked: bool,
    pub enabled: bool,
    pub separator: bool,
}

impl ToolItem {
    pub fn new(command: impl Into<String>, label: impl Into<String>) -> ToolItem {
        ToolItem {
            command: command.into(),
            label: label.into(),
            icon: None,
            tooltip: None,
            toggle: false,
            checked: false,
            enabled: true,
            separator: false,
        }
    }
    pub fn separator() -> ToolItem {
        ToolItem {
            separator: true,
            ..ToolItem::new("", "")
        }
    }
    pub fn icon(mut self, name: impl Into<String>) -> ToolItem {
        self.icon = Some(name.into());
        self
    }
    pub fn tooltip(mut self, t: impl Into<String>) -> ToolItem {
        self.tooltip = Some(t.into());
        self
    }
    /// Make it a toggle with this initial state.
    pub fn toggle(mut self, checked: bool) -> ToolItem {
        self.toggle = true;
        self.checked = checked;
        self
    }
    pub fn enabled(mut self, on: bool) -> ToolItem {
        self.enabled = on;
        self
    }
    fn text(&self) -> &str {
        if self.label.is_empty() {
            self.icon.as_deref().unwrap_or("")
        } else {
            &self.label
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Item(usize),
    More,
}

/// A row of tool buttons and separators. Items that do not fit go into a
/// "»" menu at the end (a [`MenuPanel`] popup). Clicking an item (or
/// choosing it from that menu) emits [`Event::Command`] with its command
/// id; toggles flip their checked state first. Per-item tooltips come from
/// [`ToolItem::tooltip`]. Not in the Tab chain (commands have shortcuts).
pub struct Toolbar {
    items: Vec<ToolItem>,
    text: Vec<TextCache>,
    more_text: TextCache,
    /// Logical x spans (relative to the left edge) of the visible items.
    spans: Vec<Option<(f32, f32)>>,
    more: Option<(f32, f32)>,
    bounds: Bounds,
    hover: Option<Part>,
    pressed: Option<Part>,
    /// Item index of each entry of the open overflow menu.
    menu_map: Vec<usize>,
}

const MORE: &str = "\u{bb}";

impl Toolbar {
    pub fn new(items: Vec<ToolItem>) -> Toolbar {
        let mut t = Toolbar {
            items: Vec::new(),
            text: Vec::new(),
            more_text: TextCache::default(),
            spans: Vec::new(),
            more: None,
            bounds: Bounds::default(),
            hover: None,
            pressed: None,
            menu_map: Vec::new(),
        };
        t.set_items(items);
        t
    }
    pub fn items(&self) -> &[ToolItem] {
        &self.items
    }
    /// Replace the items (configuration reload); true if they changed.
    pub fn set_items(&mut self, items: Vec<ToolItem>) -> bool {
        if items == self.items {
            return false;
        }
        self.text = items.iter().map(|_| TextCache::default()).collect();
        self.spans = vec![None; items.len()];
        self.items = items;
        self.hover = None;
        self.pressed = None;
        true
    }
    fn find(&mut self, cmd: &str) -> Option<&mut ToolItem> {
        self.items
            .iter_mut()
            .find(|i| !i.separator && i.command == cmd)
    }
    /// Check or uncheck the toggle with this command; true if it changed.
    pub fn set_checked(&mut self, cmd: &str, on: bool) -> bool {
        match self.find(cmd) {
            Some(i) if i.checked != on => {
                i.checked = on;
                true
            }
            _ => false,
        }
    }
    pub fn is_checked(&self, cmd: &str) -> Option<bool> {
        self.items
            .iter()
            .find(|i| !i.separator && i.command == cmd)
            .map(|i| i.checked)
    }
    /// Enable or disable the item with this command; true if it changed.
    pub fn set_enabled(&mut self, cmd: &str, on: bool) -> bool {
        match self.find(cmd) {
            Some(i) if i.enabled != on => {
                i.enabled = on;
                true
            }
            _ => false,
        }
    }
    /// How many items (separators included) are in the overflow menu after
    /// the last layout.
    pub fn overflowed(&self) -> usize {
        if self.more.is_none() {
            return 0;
        }
        self.spans.iter().filter(|s| s.is_none()).count()
    }

    /// Item widths (logical): text + padding (at least square for height
    /// `h`), separators `sm`.
    fn widths(
        &mut self,
        ts: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        look: &crate::Look,
        scale: f32,
        h: f32,
    ) -> Vec<f32> {
        (0..self.items.len())
            .map(|i| {
                let it = &self.items[i];
                if it.separator {
                    theme.metrics.sm
                } else {
                    let tw = self.text[i]
                        .get(ts, theme, look, it.text(), scale)
                        .width()
                        .ceil();
                    (tw + 2.0 * look.pad_x).max(h)
                }
            })
            .collect()
    }

    /// Lay the items out in `b` (logical): what fits, then the overflow
    /// button.
    fn arrange(
        &mut self,
        ts: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        look: &crate::Look,
        scale: f32,
        b: Bounds,
    ) {
        let h = b.h().max(1.0);
        let widths = self.widths(ts, theme, look, scale, h);
        self.bounds = b;
        self.spans = vec![None; self.items.len()];
        self.more = None;
        let total: f32 = widths.iter().sum();
        let avail = if total <= b.w() { b.w() } else { b.w() - h };
        let mut x = 0.0;
        let mut last_visible = None;
        for (i, w) in widths.iter().enumerate() {
            if x + w > avail {
                break;
            }
            self.spans[i] = Some((x, x + w));
            last_visible = Some(i);
            x += w;
        }
        if total > b.w() {
            // No separator right before the overflow button.
            if let Some(i) = last_visible
                && self.items[i].separator
            {
                x = self.spans[i].map_or(x, |s| s.0);
                self.spans[i] = None;
            }
            self.more = Some((x, x + h));
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<Part> {
        let b = self.bounds;
        if !b.contains(x, y) {
            return None;
        }
        let rx = x - b.x0;
        if let Some((a, e)) = self.more
            && rx >= a
            && rx < e
        {
            return Some(Part::More);
        }
        self.spans.iter().enumerate().find_map(|(i, s)| match s {
            Some((a, e)) if rx >= *a && rx < *e && !self.items[i].separator => Some(Part::Item(i)),
            _ => None,
        })
    }

    fn part_bounds(&self, p: Part) -> Option<Bounds> {
        let (a, e) = match p {
            Part::More => self.more?,
            Part::Item(i) => (*self.spans.get(i)?)?,
        };
        let b = self.bounds;
        Some(Bounds::new(b.x0 + a, b.y0, b.x0 + e, b.y1))
    }

    fn activate(&mut self, cx: &mut Cx<'_>, i: usize) {
        let Some(it) = self.items.get_mut(i) else {
            return;
        };
        if !it.enabled || it.separator {
            return;
        }
        if it.toggle {
            it.checked = !it.checked;
        }
        cx.emit(Event::Command(it.command.clone()));
        cx.repaint();
    }

    fn open_more(&mut self, cx: &mut Cx<'_>) {
        let Some(anchor) = self.part_bounds(Part::More) else {
            return;
        };
        let mut entries = Vec::new();
        self.menu_map.clear();
        for (i, it) in self.items.iter().enumerate() {
            if self.spans[i].is_some() {
                continue;
            }
            if it.separator {
                if entries
                    .last()
                    .is_some_and(|e: &MenuItem| e.kind != super::ItemKind::Separator)
                {
                    entries.push(MenuItem::separator());
                    self.menu_map.push(usize::MAX);
                }
                continue;
            }
            let mut e = MenuItem::new(menu_label(it.text()), it.command.clone());
            if it.toggle {
                e = e.checkable(it.checked);
            }
            if !it.enabled {
                e = e.disabled();
            }
            entries.push(e);
            self.menu_map.push(i);
        }
        if entries
            .last()
            .is_some_and(|e| e.kind == super::ItemKind::Separator)
        {
            entries.pop();
            self.menu_map.pop();
        }
        let menu = Menu::new(entries).with_accels(cx.shortcuts);
        let panel = MenuPanel::new(menu, false, false);
        cx.open_popup(PopupSpec::below(anchor, WidgetPopup::boxed(panel)));
    }
}

impl Widget for Toolbar {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.toolbar);
        let h = cx.theme.metrics.control_h;
        let w = self
            .widths(cx.text, cx.theme, &look, cx.scale, h)
            .iter()
            .sum();
        Measured::from((w, h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.toolbar);
        let s = cx.scale;
        let m = cx.theme.metrics;
        self.arrange(cx.text, cx.theme, &look, s, cx.bounds);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let lw = cx.line(1.0);
        let parts = (0..self.items.len())
            .map(Part::Item)
            .chain(std::iter::once(Part::More));
        for p in parts {
            let Some(b) = self.part_bounds(p) else {
                continue;
            };
            let r = snap(b, s);
            if let Part::Item(i) = p
                && self.items[i].separator
            {
                let x = r.x0 + (r.w() - lw) / 2;
                let inset = crate::geom::px(m.xs, s);
                cx.painter.fill(
                    PxRect::new(x, r.y0 + inset, x + lw, r.y1 - inset),
                    look.border,
                );
                continue;
            }
            let enabled = match p {
                Part::Item(i) => self.items[i].enabled,
                Part::More => true,
            };
            let checked = matches!(p, Part::Item(i) if self.items[i].checked);
            let hover = enabled && !cx.disabled && self.hover == Some(p);
            let down = checked || (hover && self.pressed == Some(p));
            flat_button(cx, &look, r, hover, down);
            let fg = if enabled { look.fg } else { look.muted };
            let l = match p {
                Part::Item(i) => {
                    self.text[i].get(cx.text, cx.theme, &look, self.items[i].text(), s)
                }
                Part::More => self.more_text.get(cx.text, cx.theme, &look, MORE, s),
            };
            let tw = (l.width() * s).round() as i32;
            let (x, mut y) = text_origin(r, ((r.w() - tw) / 2).max(0), l, s);
            if down {
                y += lw as f32;
            }
            cx.painter.text(cx.text, l, x, y, fg);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let look = cx.look(&cx.theme.toolbar);
        self.arrange(cx.text, cx.theme, &look, cx.scale, cx.bounds);
        match ev {
            Input::PointerMove { x, y } => {
                let h = self.hit(*x, *y);
                if h != self.hover {
                    self.hover = h;
                    cx.repaint();
                }
                true
            }
            Input::PointerLeave => {
                self.hover = None;
                cx.repaint();
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                let h = self.hit(*x, *y);
                self.hover = h;
                self.pressed = h;
                if h == Some(Part::More) {
                    self.pressed = None;
                    self.open_more(cx);
                }
                cx.repaint();
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                let p = self.pressed.take();
                if let Some(Part::Item(i)) = p
                    && self.hit(*x, *y) == p
                {
                    self.activate(cx, i);
                }
                cx.repaint();
                true
            }
            Input::Popup(PopupResult::Chosen(path)) => {
                if let Some(&i) = path.first().and_then(|j| self.menu_map.get(*j)) {
                    self.activate(cx, i);
                }
                true
            }
            Input::Popup(_) => true,
            _ => false,
        }
    }

    fn press_feedback(&self) -> bool {
        false
    }

    fn invalidate(&mut self) {
        for t in &mut self.text {
            t.clear();
        }
        self.more_text.clear();
    }

    fn tooltip(&self) -> Option<(String, Bounds)> {
        let p = self.hover?;
        let t = match p {
            Part::Item(i) => self.items[i].tooltip.clone()?,
            Part::More => return None,
        };
        Some((t, self.part_bounds(p)?))
    }

    fn access(&self) -> Access {
        let items = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| !it.separator)
            .filter_map(|(i, it)| {
                let b = self.part_bounds(Part::Item(i))?;
                let name = it.tooltip.clone().unwrap_or_else(|| it.text().to_string());
                Some((name, it.checked, b))
            })
            .collect();
        Access {
            role: Role::Toolbar,
            items,
            ..Access::default()
        }
    }
}
