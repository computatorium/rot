use std::rc::Rc;
use std::time::Duration;

use crate::{CanvasDelegate, Cx, PaintCx, Rgba, TextLayout, TextRole, TimerId};

const TABLE: usize = 256;
const MASK: i64 = TABLE as i64 - 1;
const AMPLITUDE: f64 = 127.0;
const TICK: Duration = Duration::from_millis(100);
const RAMP: [&str; 3] = ["·", "░", "▒"];
const INK_PERMILLE: [u32; 3] = [110, 70, 50];
const SPAN: i32 = 2 * 2 * AMPLITUDE as i32 + 1;

struct Glyphs {
    key: (u64, u32),
    layouts: Vec<Rc<TextLayout>>,
    cell: (i32, i32),
}

struct Ink {
    key: (Rgba, Rgba),
    colors: [Rgba; RAMP.len()],
}

pub struct Ansi {
    sin: [i16; TABLE],
    animate: bool,
    phase: i64,
    timer: Option<TimerId>,
    glyphs: Option<Glyphs>,
    ink: Option<Ink>,
}

impl Ansi {
    pub fn new(animate: bool) -> Ansi {
        let mut sin = [0i16; TABLE];
        for (i, s) in sin.iter_mut().enumerate() {
            let a = i as f64 * std::f64::consts::TAU / TABLE as f64;
            *s = (a.sin() * AMPLITUDE) as i16;
        }
        Ansi {
            sin,
            animate,
            phase: 0,
            timer: None,
            glyphs: None,
            ink: None,
        }
    }

    pub fn set_animate(&mut self, animate: bool) {
        self.animate = animate;
    }

    fn moves(&self, cx: &Cx<'_>) -> bool {
        self.animate && cx.theme.tokens.motion.animates()
    }

    #[inline]
    fn wave(&self, i: i64) -> i32 {
        self.sin
            .get((i & MASK) as usize)
            .copied()
            .map_or(0, i32::from)
    }

    #[inline]
    fn level(&self, col: i64, row: i64) -> usize {
        let t = self.phase;
        let sum = self.wave(col * 3 + row * 5 + t) + self.wave(col * 2 - row * 3 - t / 2);
        let steps = RAMP.len() as i32 + 1;
        ((sum + 2 * AMPLITUDE as i32) * steps / SPAN).clamp(0, steps - 1) as usize
    }

    fn refresh_glyphs(&mut self, cx: &mut PaintCx<'_, '_>) {
        let style = cx.theme.role_style(TextRole::Mono);
        let key = (style.key(), cx.scale.to_bits());
        if self.glyphs.as_ref().is_some_and(|g| g.key == key) {
            return;
        }
        let layouts: Vec<Rc<TextLayout>> = RAMP
            .iter()
            .map(|s| cx.text.layout_cached(s, style, None, cx.scale))
            .collect();
        let (w, h) = layouts.iter().fold((0.0f32, 0.0f32), |(w, h), l| {
            (w.max(l.width()), h.max(l.height()))
        });
        self.glyphs = Some(Glyphs {
            key,
            layouts,
            cell: (cx.line(w).max(1), cx.line(h).max(1)),
        });
    }

    fn refresh_ink(&mut self, cx: &PaintCx<'_, '_>) {
        let c = &cx.theme.tokens.colors;
        let key = (c.background, c.accent);
        if self.ink.as_ref().is_some_and(|i| i.key == key) {
            return;
        }
        let mut colors = [c.background; RAMP.len()];
        for (slot, permille) in colors.iter_mut().zip(INK_PERMILLE) {
            *slot = c.background.mix(&c.accent, f64::from(permille) / 1000.0);
        }
        self.ink = Some(Ink { key, colors });
    }
}

impl CanvasDelegate for Ansi {
    fn content_size(&mut self, viewport: (f32, f32)) -> (f32, f32) {
        viewport
    }

    fn changed(&mut self, cx: &mut Cx<'_>) {
        if self.moves(cx) {
            if self.timer.is_none() {
                self.timer = Some(cx.set_timer(TICK));
            }
        } else if let Some(t) = self.timer.take() {
            cx.cancel_timer(t);
        }
        cx.repaint();
    }

    fn timer(&mut self, cx: &mut Cx<'_>, id: TimerId) {
        if self.timer != Some(id) {
            return;
        }
        self.timer = None;
        if !self.moves(cx) {
            return;
        }
        self.phase = self.phase.wrapping_add(1);
        self.timer = Some(cx.set_timer(TICK));
        cx.repaint();
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>, _offset: (f32, f32)) {
        let area = cx.px;
        let clip = cx.painter.clip().intersect(&area);
        if clip.is_empty() {
            return;
        }
        cx.painter.fill(clip, cx.theme.tokens.colors.background);
        self.refresh_glyphs(cx);
        self.refresh_ink(cx);
        let (Some(glyphs), Some(ink)) = (&self.glyphs, &self.ink) else {
            return;
        };
        let (cw, ch) = glyphs.cell;
        let rows = (clip.y0 - area.y0) / ch..=(clip.y1 - 1 - area.y0) / ch;
        let cols = (clip.x0 - area.x0) / cw..=(clip.x1 - 1 - area.x0) / cw;
        for row in rows {
            let y = (area.y0 + row * ch) as f32;
            for col in cols.clone() {
                let Some(level) = self.level(i64::from(col), i64::from(row)).checked_sub(1) else {
                    continue;
                };
                if let (Some(layout), Some(color)) =
                    (glyphs.layouts.get(level), ink.colors.get(level))
                {
                    let x = (area.x0 + col * cw) as f32;
                    cx.painter.text(cx.text, layout, x, y, *color);
                }
            }
        }
    }
}
