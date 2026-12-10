use std::cell::Cell;

use rot_ui::geom::{Bounds, round_step, snap};
use rot_ui::{
    Access, BUTTON_LEFT, Constraint, Cx, Event, Input, MeasureCx, Measured, PaintCx, Role, Tone,
    Widget,
};

const HEIGHT_RATIO: f32 = 1.25;
const WIDTH_RATIO: f32 = 2.0;
const MARGIN_RATIO: f32 = 0.5;
const ADJACENT_BIAS: f32 = 0.5;
const LABEL: &str = "Display arrangement";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy)]
struct View {
    k: f32,
    wx: f32,
    wy: f32,
    ox: f32,
    oy: f32,
}

impl View {
    fn fit(tiles: &[Tile], area: Bounds) -> View {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        let mut extent = 0;
        for t in tiles {
            x0 = x0.min(t.x);
            y0 = y0.min(t.y);
            x1 = x1.max(t.x + t.w);
            y1 = y1.max(t.y + t.h);
            extent = extent.max(t.w).max(t.h);
        }
        if tiles.is_empty() {
            return View {
                k: 1.0,
                wx: 0.0,
                wy: 0.0,
                ox: area.x0,
                oy: area.y0,
            };
        }
        let margin = extent as f32 * MARGIN_RATIO;
        let (wx, wy) = (x0 as f32 - margin, y0 as f32 - margin);
        let bw = ((x1 - x0) as f32 + 2.0 * margin).max(1.0);
        let bh = ((y1 - y0) as f32 + 2.0 * margin).max(1.0);
        let k = (area.w() / bw).min(area.h() / bh);
        View {
            k,
            wx,
            wy,
            ox: area.x0 + (area.w() - bw * k) / 2.0,
            oy: area.y0 + (area.h() - bh * k) / 2.0,
        }
    }

    fn rect(&self, x: i32, y: i32, w: i32, h: i32) -> Bounds {
        let x0 = self.ox + (x as f32 - self.wx) * self.k;
        let y0 = self.oy + (y as f32 - self.wy) * self.k;
        Bounds::new(x0, y0, x0 + w as f32 * self.k, y0 + h as f32 * self.k)
    }

    fn world(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.wx + (x - self.ox) / self.k,
            self.wy + (y - self.oy) / self.k,
        )
    }
}

struct Drag {
    index: usize,
    grab: (f32, f32),
    to: (i32, i32),
    view: View,
}

pub struct Arrange {
    tiles: Vec<Tile>,
    drag: Option<Drag>,
    placed: Cell<Option<(String, i32, i32)>>,
}

fn overlaps(a: (i32, i32, i32, i32), b: &Tile) -> bool {
    a.0 < b.x + b.w && b.x < a.0 + a.2 && a.1 < b.y + b.h && b.y < a.1 + a.3
}

fn pull(value: f32, candidates: impl Iterator<Item = (f32, f32)>, reach: f32) -> f32 {
    let mut best = (reach, value);
    for (at, bias) in candidates {
        let d = (at - value).abs() * bias;
        if d < best.0 {
            best = (d, at);
        }
    }
    best.1
}

impl Arrange {
    pub fn new(tiles: Vec<Tile>) -> Arrange {
        Arrange {
            tiles,
            drag: None,
            placed: Cell::new(None),
        }
    }

    pub fn set_tiles(&mut self, tiles: Vec<Tile>) -> bool {
        if self.drag.is_some() || self.tiles == tiles {
            return false;
        }
        self.tiles = tiles;
        true
    }

    pub fn take_placed(&self) -> Option<(String, i32, i32)> {
        self.placed.take()
    }

    fn snapped(&self, index: usize, at: (f32, f32), reach: f32) -> (i32, i32) {
        let Some(me) = self.tiles.get(index) else {
            return (0, 0);
        };
        let others = || {
            self.tiles
                .iter()
                .enumerate()
                .filter(move |(i, _)| *i != index)
                .map(|(_, t)| t)
        };
        let x = pull(
            at.0,
            others().flat_map(|o| {
                [
                    ((o.x + o.w) as f32, ADJACENT_BIAS),
                    ((o.x - me.w) as f32, ADJACENT_BIAS),
                    (o.x as f32, 1.0),
                    ((o.x + o.w - me.w) as f32, 1.0),
                ]
            }),
            reach,
        );
        let y = pull(
            at.1,
            others().flat_map(|o| {
                [
                    ((o.y + o.h) as f32, ADJACENT_BIAS),
                    ((o.y - me.h) as f32, ADJACENT_BIAS),
                    (o.y as f32, 1.0),
                    ((o.y + o.h - me.h) as f32, 1.0),
                ]
            }),
            reach,
        );
        (
            round_step(f64::from(x), 1.0) as i32,
            round_step(f64::from(y), 1.0) as i32,
        )
    }

    fn clashes(&self, index: usize, to: (i32, i32)) -> bool {
        let Some(me) = self.tiles.get(index) else {
            return false;
        };
        let moved = (to.0, to.1, me.w, me.h);
        self.tiles
            .iter()
            .enumerate()
            .any(|(i, t)| i != index && overlaps(moved, t))
    }

    fn hit(&self, view: View, x: f32, y: f32) -> Option<usize> {
        self.tiles
            .iter()
            .enumerate()
            .rev()
            .find(|(_, t)| view.rect(t.x, t.y, t.w, t.h).contains(x, y))
            .map(|(i, _)| i)
    }
}

impl Widget for Arrange {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        let base = cx.theme.metrics.icon_xl3;
        Measured::new(c.max_w().unwrap_or(base * WIDTH_RATIO), base * HEIGHT_RATIO)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let s = cx.scale;
        let field = cx.look(&cx.theme.input);
        let list = cx.look(&cx.theme.list);
        let button = cx.look(&cx.theme.button);
        let area = cx.bounds;
        if let Some(bg) = field.bg {
            cx.painter.fill(snap(area, s), bg);
        }
        let lw = cx.line(cx.theme.metrics.border);
        cx.painter.frame(snap(area, s), lw, field.border);
        let view = self
            .drag
            .as_ref()
            .map_or_else(|| View::fit(&self.tiles, area), |d| d.view);
        let pad = rot_ui::geom::px(cx.theme.metrics.sm, s);
        let style = cx.theme.text_style(&cx.theme.label).clone();
        let clip = cx.painter.clip();
        for (i, t) in self.tiles.iter().enumerate() {
            let moving = self.drag.as_ref().filter(|d| d.index == i);
            let (x, y) = moving.map_or((t.x, t.y), |d| d.to);
            let rp = snap(view.rect(x, y, t.w, t.h), s);
            let clash = moving.is_some() && self.clashes(i, (x, y));
            let (fill, fg) = if moving.is_some() {
                (Some(list.selection), list.selection_text)
            } else {
                (button.bg.or(list.bg_hover), button.fg)
            };
            if let Some(fill) = fill {
                cx.painter.fill(rp, fill);
            }
            let edge = if clash {
                cx.tone(&field, Tone::Urgent)
            } else {
                field.border
            };
            cx.painter.frame(rp, lw, edge);
            let layout = cx.text.layout(&t.name, &style, None, s);
            cx.painter.set_clip(clip.intersect(&rp));
            cx.painter.text(
                cx.text,
                &layout,
                (rp.x0 + pad) as f32,
                (rp.y0 + pad) as f32,
                fg,
            );
            cx.painter.set_clip(clip);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                let view = View::fit(&self.tiles, cx.bounds);
                let Some(index) = self.hit(view, *x, *y) else {
                    return false;
                };
                let Some(t) = self.tiles.get(index) else {
                    return false;
                };
                let (wx, wy) = view.world(*x, *y);
                self.drag = Some(Drag {
                    index,
                    grab: (wx - t.x as f32, wy - t.y as f32),
                    to: (t.x, t.y),
                    view,
                });
                cx.repaint();
                true
            }
            Input::PointerMove { x, y } => {
                let Some(d) = &self.drag else {
                    return false;
                };
                let (wx, wy) = d.view.world(*x, *y);
                let reach = cx.theme.metrics.md / d.view.k;
                let at = (wx - d.grab.0, wy - d.grab.1);
                let to = self.snapped(d.index, at, reach);
                if let Some(d) = &mut self.drag {
                    d.to = to;
                }
                cx.repaint();
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => {
                let Some(d) = self.drag.take() else {
                    return false;
                };
                cx.repaint();
                let moved = self
                    .tiles
                    .get(d.index)
                    .filter(|t| (t.x, t.y) != d.to && !self.clashes(d.index, d.to));
                if let Some(t) = moved {
                    self.placed.set(Some((t.name.clone(), d.to.0, d.to.1)));
                    cx.emit(Event::Changed(cx.id));
                }
                true
            }
            _ => false,
        }
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Image,
            label: Some(LABEL.to_string()),
            ..Access::default()
        }
    }
}
