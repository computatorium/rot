use rot_ui::{CanvasDelegate, Cx, FrameTime, PaintCx, PixelOrder, Rgba, Tokens};

const TABLE: usize = 256;
const MASK: i64 = TABLE as i64 - 1;
const TARGET_CELLS: i64 = 120_000;
const CYCLE_SWEEPS: u64 = 8;
const PHASE_ONE: u64 = 1 << 16;
const STOPS: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Strength {
    Welcome,
    Progress,
}

impl Strength {
    fn glow(self) -> f64 {
        match self {
            Strength::Welcome => 0.55,
            Strength::Progress => 0.32,
        }
    }
}

struct Wave {
    sin: [i16; TABLE],
}

impl Wave {
    fn new() -> Wave {
        let mut sin = [0i16; TABLE];
        for (i, s) in sin.iter_mut().enumerate() {
            let a = i as f64 * std::f64::consts::TAU / TABLE as f64;
            *s = (a.sin() * 127.0) as i16;
        }
        Wave { sin }
    }

    #[inline]
    fn at(&self, i: i64) -> i32 {
        self.sin
            .get((i & MASK) as usize)
            .copied()
            .map_or(0, i32::from)
    }
}

fn pack(order: PixelOrder, c: Rgba) -> [u8; 4] {
    match order {
        PixelOrder::Rgba => [c.r, c.g, c.b, 255],
        PixelOrder::Bgra => [c.b, c.g, c.r, 255],
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Key {
    colors: [Rgba; 4],
    order: PixelOrder,
}

pub struct Plasma {
    wave: Wave,
    lut: [[u8; 4]; TABLE],
    key: Option<Key>,
    strength: Strength,
    animate: bool,
    phase: u64,
    cell: i32,
    cols: Vec<i32>,
    rows: Vec<i32>,
    diag: Vec<i32>,
    line: Vec<[u8; 4]>,
    wide: Vec<[u8; 4]>,
    wide_row: Option<i32>,
    size: (i32, i32),
    animating: bool,
}

impl Plasma {
    pub fn new(strength: Strength, animate: bool) -> Plasma {
        Plasma {
            wave: Wave::new(),
            lut: [[0; 4]; TABLE],
            key: None,
            strength,
            animate,
            phase: 0,
            cell: 1,
            cols: Vec::new(),
            rows: Vec::new(),
            diag: Vec::new(),
            line: Vec::new(),
            wide: Vec::new(),
            wide_row: None,
            size: (0, 0),
            animating: false,
        }
    }

    pub fn set_strength(&mut self, s: Strength) {
        if self.strength != s {
            self.strength = s;
            self.key = None;
        }
    }

    fn moves(&self, theme: &rot_ui::Theme) -> bool {
        self.animate && theme.tokens.motion.animates()
    }

    fn palette(&mut self, t: &Tokens, order: PixelOrder) {
        let c = &t.colors;
        let key = Key {
            colors: [c.sunken, c.background, c.surface, c.accent],
            order,
        };
        if self.key.as_ref() == Some(&key) {
            return;
        }
        let glow = c.surface.mix(&c.accent, self.strength.glow());
        let stops = [
            c.sunken,
            c.background,
            c.surface,
            glow,
            c.surface,
            c.background,
        ];
        for (i, slot) in self.lut.iter_mut().enumerate() {
            let pos = i * STOPS * 1024 / TABLE;
            let (a, f) = (pos / 1024, (pos % 1024) as f64 / 1024.0);
            let from = stops.get(a % STOPS).unwrap_or(&c.background);
            let to = stops.get((a + 1) % STOPS).unwrap_or(&c.background);
            *slot = pack(order, from.mix(to, f));
        }
        self.key = Some(key);
    }

    fn resize(&mut self, w: i32, h: i32) {
        if self.size == (w, h) {
            return;
        }
        self.size = (w, h);
        let area = i64::from(w.max(1)) * i64::from(h.max(1));
        let mut cell = 1i64;
        while area / (cell * cell) > TARGET_CELLS {
            cell += 1;
        }
        self.cell = cell as i32;
        let lw = ((w + self.cell - 1) / self.cell).max(0) as usize;
        let lh = ((h + self.cell - 1) / self.cell).max(0) as usize;
        self.cols.clear();
        self.cols.resize(lw, 0);
        self.rows.clear();
        self.rows.resize(lh, 0);
        self.diag.clear();
        self.diag.resize(lw + lh, 0);
        self.line.clear();
        self.line.resize(lw, [0; 4]);
        self.wide.clear();
        self.wide.resize(w.max(0) as usize, [0; 4]);
        self.wide_row = None;
    }

    fn fields(&mut self, moving: bool) {
        let t = (self.phase & (PHASE_ONE - 1)) as i64;
        let step = |k: i64| t * k * TABLE as i64 / PHASE_ONE as i64;
        let w = &self.wave;
        for (x, c) in self.cols.iter_mut().enumerate() {
            let x = x as i64;
            *c = if moving {
                w.at(x * 3 + step(1)) + w.at(x * 5 - step(2))
            } else {
                0
            };
        }
        for (y, r) in self.rows.iter_mut().enumerate() {
            let y = y as i64;
            *r = if moving {
                w.at(y * 4 - step(1)) + w.at(y * 7 + step(3))
            } else {
                0
            };
        }
        let span = self.diag.len().max(1) as i64;
        for (d, v) in self.diag.iter_mut().enumerate() {
            let d = d as i64;
            *v = if moving {
                w.at(d * 2 + step(2))
            } else {
                ((d * TABLE as i64 / span) * 2 - TABLE as i64) as i32
            };
        }
    }

    fn fill_line(&mut self, ly: usize) {
        let r = self.rows.get(ly).copied().unwrap_or(0);
        for (lx, dst) in self.line.iter_mut().enumerate() {
            let c = self.cols.get(lx).copied().unwrap_or(0);
            let d = self.diag.get(lx + ly).copied().unwrap_or(0);
            let i = ((c + r + d) / 3 + 128) as usize & (TABLE - 1);
            if let Some(src) = self.lut.get(i) {
                *dst = *src;
            }
        }
    }
}

impl CanvasDelegate for Plasma {
    fn content_size(&mut self, viewport: (f32, f32)) -> (f32, f32) {
        viewport
    }

    fn changed(&mut self, cx: &mut Cx<'_>) {
        let on = self.moves(cx.theme);
        if on && !self.animating {
            cx.request_frame();
        }
        self.animating = on;
        cx.repaint();
    }

    fn frame(&mut self, cx: &mut Cx<'_>, t: FrameTime) {
        if !self.moves(cx.theme) {
            self.animating = false;
            cx.repaint();
            return;
        }
        let sweep_us = u64::from(cx.theme.tokens.motion.sweep_ms.max(1)) * 1000 * CYCLE_SWEEPS;
        let dt = u64::try_from(t.dt.as_micros()).unwrap_or(0);
        self.phase = self.phase.wrapping_add(dt * PHASE_ONE / sweep_us);
        self.animating = true;
        cx.repaint();
        cx.request_frame();
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>, _offset: (f32, f32)) {
        let area = cx.px;
        let clip = cx.painter.clip().intersect(&area);
        if clip.is_empty() {
            return;
        }
        let order = cx.painter.order();
        self.palette(&cx.theme.tokens, order);
        self.resize(area.w(), area.h());
        let moving = self.animating && self.moves(cx.theme);
        self.fields(moving);
        let cell = self.cell;
        let width = area.w();
        self.wide_row = None;
        cx.painter.with_rows(clip, |x0, y, row| {
            let ly = (y - area.y0) / cell;
            if self.wide_row != Some(ly) {
                self.fill_line(ly.max(0) as usize);
                for (chunk, c) in self.wide.chunks_mut(cell as usize).zip(&self.line) {
                    chunk.fill(*c);
                }
                self.wide_row = Some(ly);
            }
            let from = (x0 - area.x0).clamp(0, width) as usize;
            if let Some(src) = self.wide.get(from..) {
                for (d, s) in row.iter_mut().zip(src) {
                    *d = *s;
                }
            }
        });
    }
}
