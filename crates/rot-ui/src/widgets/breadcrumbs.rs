use crate::geom::{Bounds, snap};
use crate::popup::{PopupResult, PopupSpec, WidgetPopup};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, PaintCx, Role, Widget};
use crate::widget::{Constraint, MeasureCx, Measured};

use super::toolbar::{flat_button, menu_label};
use super::{Menu, MenuItem, MenuPanel, TextCache, text_origin};

const SEP: &str = "\u{203a}";
const MORE: &str = "\u{2026}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Seg(usize),
    More,
    Sep,
}

/// A path as flat segment buttons with separators (`a › b › c`). When too
/// narrow, leading segments go into a "…" menu (the last segment always
/// shows). Clicking segment `i` (or choosing it from the menu) emits
/// [`Event::SelectionChanged`]`(id, i)`.
pub struct Breadcrumbs {
    segs: Vec<String>,
    text: Vec<TextCache>,
    sep_l: TextCache,
    more_l: TextCache,
    /// Laid-out parts: kind and logical x span relative to the left edge.
    parts: Vec<(Part, f32, f32)>,
    elided: usize,
    bounds: Bounds,
    hover: Option<Part>,
    pressed: Option<Part>,
}

impl Breadcrumbs {
    pub fn new(segments: Vec<String>) -> Breadcrumbs {
        let mut b = Breadcrumbs {
            segs: Vec::new(),
            text: Vec::new(),
            sep_l: TextCache::default(),
            more_l: TextCache::default(),
            parts: Vec::new(),
            elided: 0,
            bounds: Bounds::default(),
            hover: None,
            pressed: None,
        };
        b.set_value(segments);
        b
    }
    pub fn value(&self) -> &[String] {
        &self.segs
    }
    /// Replace the path; true if it changed.
    pub fn set_value(&mut self, segs: Vec<String>) -> bool {
        if segs == self.segs {
            return false;
        }
        self.text = segs.iter().map(|_| TextCache::default()).collect();
        self.segs = segs;
        self.hover = None;
        self.pressed = None;
        true
    }
    /// How many leading segments are in the "…" menu after the last layout.
    pub fn elided(&self) -> usize {
        self.elided
    }

    /// Widths (logical) of each segment button, a separator and "…".
    fn widths(
        &mut self,
        ts: &mut rot_text::TextSystem,
        th: &crate::Theme,
        look: &crate::Look,
        s: f32,
    ) -> (Vec<f32>, f32, f32) {
        let pad = 2.0 * look.pad_x;
        let segs = (0..self.segs.len())
            .map(|i| {
                let t = &self.segs[i];
                self.text[i].get(ts, th, look, t, s).width().ceil() + pad
            })
            .collect();
        let sep = self.sep_l.get(ts, th, look, SEP, s).width().ceil() + 2.0 * th.metrics.xs;
        let more = self.more_l.get(ts, th, look, MORE, s).width().ceil() + pad;
        (segs, sep, more)
    }

    fn arrange(
        &mut self,
        ts: &mut rot_text::TextSystem,
        th: &crate::Theme,
        look: &crate::Look,
        s: f32,
        b: Bounds,
    ) {
        self.bounds = b;
        self.parts.clear();
        let n = self.segs.len();
        if n == 0 {
            self.elided = 0;
            return;
        }
        let (w, sep, more) = self.widths(ts, th, look, s);
        let need = |k: usize| -> f32 {
            let lead = if k > 0 { more + sep } else { 0.0 };
            lead + w[k..].iter().sum::<f32>() + (n - k - 1) as f32 * sep
        };
        let k = (0..n).find(|&k| need(k) <= b.w()).unwrap_or(n - 1);
        self.elided = k;
        let mut x = 0.0;
        if k > 0 {
            self.parts.push((Part::More, x, x + more));
            x += more;
            self.parts.push((Part::Sep, x, x + sep));
            x += sep;
        }
        for (i, wi) in w.iter().enumerate().skip(k) {
            if i > k {
                self.parts.push((Part::Sep, x, x + sep));
                x += sep;
            }
            self.parts.push((Part::Seg(i), x, x + wi));
            x += wi;
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<Part> {
        if !self.bounds.contains(x, y) {
            return None;
        }
        let rx = x - self.bounds.x0;
        self.parts
            .iter()
            .find(|(p, a, e)| *p != Part::Sep && rx >= *a && rx < *e)
            .map(|(p, ..)| *p)
    }

    fn part_bounds(&self, a: f32, e: f32) -> Bounds {
        let b = self.bounds;
        Bounds::new(b.x0 + a, b.y0, (b.x0 + e).min(b.x1), b.y1)
    }
}

impl Widget for Breadcrumbs {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.toolbar);
        let (w, sep, _) = self.widths(cx.text, cx.theme, &look, cx.scale);
        let total = w.iter().sum::<f32>() + w.len().saturating_sub(1) as f32 * sep;
        Measured::from((total, cx.theme.metrics.control_h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.toolbar);
        let s = cx.scale;
        self.arrange(cx.text, cx.theme, &look, s, cx.bounds);
        let clip = cx.painter.clip();
        cx.painter.set_clip(clip.intersect(&cx.px));
        let lw = cx.line(1.0);
        for j in 0..self.parts.len() {
            let (p, a, e) = self.parts[j];
            let r = snap(self.part_bounds(a, e), s);
            let mut fg = look.fg;
            let mut down = false;
            if p == Part::Sep {
                fg = look.muted;
            } else {
                let hover = !cx.disabled && self.hover == Some(p);
                down = hover && self.pressed == Some(p);
                flat_button(cx, &look, r, hover, down);
            }
            let l = match p {
                Part::Seg(i) => self.text[i].get(cx.text, cx.theme, &look, &self.segs[i], s),
                Part::More => self.more_l.get(cx.text, cx.theme, &look, MORE, s),
                Part::Sep => self.sep_l.get(cx.text, cx.theme, &look, SEP, s),
            };
            let tw = (l.width() * s).round() as i32;
            let (x, mut y) = text_origin(r, ((r.w() - tw) / 2).max(0), l, s);
            if down {
                y += lw as f32;
            }
            cx.painter.text(cx.text, l, x, y, fg);
        }
        cx.painter.set_clip(clip);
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
                if h == Some(Part::More)
                    && let Some(&(_, a, e)) = self.parts.first()
                {
                    self.pressed = None;
                    let items = self.segs[..self.elided]
                        .iter()
                        .enumerate()
                        .map(|(i, t)| MenuItem::new(menu_label(t), i.to_string()))
                        .collect();
                    let panel = MenuPanel::new(Menu::new(items), false, false);
                    let anchor = self.part_bounds(a, e);
                    cx.open_popup(PopupSpec::below(anchor, WidgetPopup::boxed(panel)));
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
                if let Some(Part::Seg(i)) = p
                    && self.hit(*x, *y) == p
                {
                    cx.emit(Event::SelectionChanged(cx.id, i));
                }
                cx.repaint();
                true
            }
            Input::Popup(PopupResult::Chosen(path)) => {
                if let Some(&i) = path.first()
                    && i < self.segs.len()
                {
                    cx.emit(Event::SelectionChanged(cx.id, i));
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
        self.sep_l.clear();
        self.more_l.clear();
    }

    fn access(&self) -> Access {
        let items = self
            .parts
            .iter()
            .filter_map(|(p, a, e)| {
                let name = match p {
                    Part::Seg(i) => self.segs[*i].clone(),
                    Part::More => MORE.to_string(),
                    Part::Sep => return None,
                };
                Some((name, false, self.part_bounds(*a, *e)))
            })
            .collect();
        Access {
            role: Role::Navigation,
            label: self.segs.last().cloned(),
            items,
            ..Access::default()
        }
    }
}
