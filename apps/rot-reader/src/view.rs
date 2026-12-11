use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use rot_base::Lru;
use rot_ui::geom::{px, snap};
use rot_ui::{
    BUTTON_LEFT, BUTTON_RIGHT, Bounds, CanvasDelegate, CursorShape, Cx, Event, Fit, Image, Input,
    PaintCx, Point, PxRect, Rgba, WHEEL_STEP, Zoom,
};

use crate::engine::{
    Field, Handle, MarkKind, PageData, Rc4, Request, TILE, Target, TileKey, bucket_for,
    bucket_scale, device_size,
};

pub const PX_PER_PT: f32 = 96.0 / 72.0;
pub const ACTIVATED: usize = 0;
pub const ADVANCE: usize = 1;
const HIT_ALPHA: u8 = 110;
const CURRENT_ALPHA: u8 = 170;
const SELECT_ALPHA: u8 = 120;
const FOCUS_THIRD: f32 = 3.0;
const MAX_DATA: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Continuous,
    Single,
}

#[derive(Clone, Copy, Debug)]
struct Row {
    a: Option<usize>,
    b: Option<usize>,
    pair: bool,
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    page: usize,
    b: Bounds,
}

#[derive(Clone, Copy, Debug)]
struct RowGeo {
    y: f32,
    h: f32,
    slots: [Option<Slot>; 2],
}

#[derive(Clone, Debug)]
pub enum Action {
    Link(Target),
    Field {
        page: usize,
        field: Field,
    },
    Mark {
        page: usize,
        index: usize,
        text: String,
    },
}

#[derive(Clone, Debug)]
pub struct Context {
    pub page: usize,
    pub at: (f32, f32),
    pub mark: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Pos {
    page: usize,
    idx: usize,
}

#[derive(Clone, Copy, Debug)]
struct Sel {
    anchor: Pos,
    head: Pos,
}

impl Sel {
    fn ordered(&self) -> (Pos, Pos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

fn to_display(rot: u8, size: (f32, f32), p: (f32, f32)) -> (f32, f32) {
    let (w, h) = size;
    match rot % 4 {
        0 => p,
        1 => (h - p.1, p.0),
        2 => (w - p.0, h - p.1),
        _ => (p.1, w - p.0),
    }
}

fn from_display(rot: u8, size: (f32, f32), p: (f32, f32)) -> (f32, f32) {
    let (w, h) = size;
    match rot % 4 {
        0 => p,
        1 => (p.1, h - p.0),
        2 => (w - p.0, h - p.1),
        _ => (w - p.1, p.0),
    }
}

fn line_for(d: &PageData, y: f32) -> Option<(usize, &crate::engine::Line)> {
    let mut best: Option<(f32, usize, &crate::engine::Line)> = None;
    let mut base = 0;
    for l in &d.lines {
        let dy = if y < l.rect[1] {
            l.rect[1] - y
        } else if y > l.rect[3] {
            y - l.rect[3]
        } else {
            0.0
        };
        if best.is_none_or(|b| dy < b.0) {
            best = Some((dy, base, l));
        }
        base += l.chars.len();
    }
    best.map(|b| (b.1, b.2))
}

fn hit_char(d: &PageData, x: f32, y: f32) -> Option<usize> {
    let (base, line) = line_for(d, y)?;
    let k = line
        .chars
        .iter()
        .position(|c| x <= c.rect[2])
        .unwrap_or(line.chars.len().saturating_sub(1));
    Some(base + k)
}

fn line_span(d: &PageData, idx: usize) -> Option<(usize, usize)> {
    let mut base = 0;
    for l in &d.lines {
        let end = base + l.chars.len();
        if idx < end {
            return Some((base, end.saturating_sub(1)));
        }
        base = end;
    }
    None
}

fn word_span(d: &PageData, idx: usize) -> Option<(usize, usize)> {
    let (lo, hi) = line_span(d, idx)?;
    let chars: Vec<char> = d
        .lines
        .iter()
        .flat_map(|l| l.chars.iter().map(|c| c.ch))
        .collect();
    let word = |i: usize| chars.get(i).is_some_and(|c| c.is_alphanumeric());
    if !word(idx) {
        return Some((idx, idx));
    }
    let mut a = idx;
    while a > lo && word(a - 1) {
        a -= 1;
    }
    let mut b = idx;
    while b < hi && word(b + 1) {
        b += 1;
    }
    Some((a, b))
}

fn union(r: &mut Option<Rc4>, c: Rc4) {
    *r = Some(match r {
        Some(u) => [
            u[0].min(c[0]),
            u[1].min(c[1]),
            u[2].max(c[2]),
            u[3].max(c[3]),
        ],
        None => c,
    });
}

fn inside(r: &Rc4, x: f32, y: f32) -> bool {
    x >= r[0] && x <= r[2] && y >= r[1] && y <= r[3]
}

pub struct View {
    engine: Option<Handle>,
    cache: Lru<TileKey, Image>,
    inflight: HashSet<TileKey>,
    visible: Vec<TileKey>,
    pages: Vec<(f32, f32)>,
    fallback: (f32, f32),
    datas: BTreeMap<usize, Arc<PageData>>,
    asked: HashSet<usize>,
    rot: u8,
    night: bool,
    mode: Mode,
    dual: bool,
    first_single: bool,
    presenting: bool,
    zoom: Zoom,
    gap: f32,
    view: (f32, f32),
    offset: (f32, f32),
    scale: f32,
    rows: Vec<Row>,
    geo: Vec<RowGeo>,
    content: (f32, f32),
    current: usize,
    pending: Option<(Point, Point)>,
    hits: BTreeMap<usize, Vec<Rc4>>,
    hit_focus: Option<(usize, usize)>,
    sel: Option<Sel>,
    dragging: bool,
    moved: bool,
    hover_link: Option<Target>,
    cursor: CursorShape,
    action: Option<Action>,
    context: Option<Context>,
}

impl View {
    pub fn new(gap: f32, cache_bytes: usize) -> View {
        View {
            engine: None,
            cache: Lru::new(cache_bytes),
            inflight: HashSet::new(),
            visible: Vec::new(),
            pages: Vec::new(),
            fallback: (1.0, 1.0),
            datas: BTreeMap::new(),
            asked: HashSet::new(),
            rot: 0,
            night: false,
            mode: Mode::Continuous,
            dual: false,
            first_single: true,
            presenting: false,
            zoom: Zoom::new(Fit::Width),
            gap,
            view: (0.0, 0.0),
            offset: (0.0, 0.0),
            scale: 1.0,
            rows: Vec::new(),
            geo: Vec::new(),
            content: (0.0, 0.0),
            current: 0,
            pending: None,
            hits: BTreeMap::new(),
            hit_focus: None,
            sel: None,
            dragging: false,
            moved: false,
            hover_link: None,
            cursor: CursorShape::Default,
            action: None,
            context: None,
        }
    }

    pub fn set_cache_bytes(&mut self, bytes: usize) {
        self.cache = Lru::new(bytes);
        self.inflight.clear();
        self.visible.clear();
    }

    pub fn open(&mut self, engine: Handle, pages: usize, first: (f32, f32)) {
        self.engine = Some(engine);
        self.fallback = first;
        self.pages = vec![first; pages];
        self.current = self.current.min(pages.saturating_sub(1));
        self.wipe();
        self.rebuild_rows();
        self.relayout();
    }

    pub fn close(&mut self) {
        self.engine = None;
        self.pages.clear();
        self.current = 0;
        self.wipe();
        self.rows.clear();
        self.geo.clear();
        self.content = (0.0, 0.0);
        self.pending = None;
    }

    pub fn is_open(&self) -> bool {
        self.engine.is_some() && !self.pages.is_empty()
    }

    pub fn wipe(&mut self) {
        self.cache.clear();
        self.inflight.clear();
        self.visible.clear();
        self.datas.clear();
        self.asked.clear();
        self.hits.clear();
        self.hit_focus = None;
        self.sel = None;
        self.hover_link = None;
        self.action = None;
        self.context = None;
    }

    pub fn invalidate(&mut self) {
        self.cache.clear();
        self.inflight.clear();
        self.visible.clear();
        self.datas.clear();
        self.asked.clear();
    }

    pub fn current(&self) -> usize {
        self.current
    }

    pub fn level(&self) -> f32 {
        self.zoom.level()
    }

    pub fn fit(&self) -> Fit {
        self.zoom.fit()
    }

    pub fn rotation(&self) -> u8 {
        self.rot
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn dual(&self) -> bool {
        self.dual
    }

    pub fn night(&self) -> bool {
        self.night
    }

    pub fn hover_link(&self) -> Option<&Target> {
        self.hover_link.as_ref()
    }

    pub fn take_action(&mut self) -> Option<Action> {
        self.action.take()
    }

    pub fn context(&self) -> Option<&Context> {
        self.context.as_ref()
    }

    pub fn tile_arrived(&mut self, key: TileKey, img: Image) {
        self.inflight.remove(&key);
        let cost = img.width() as usize * img.height() as usize * 4;
        self.cache.insert(key, img, cost);
    }

    pub fn tile_failed(&mut self, key: TileKey) {
        self.inflight.remove(&key);
    }

    pub fn set_data(&mut self, data: Arc<PageData>) {
        if self.datas.len() >= MAX_DATA {
            self.datas.clear();
            self.asked.clear();
        }
        self.asked.insert(data.page);
        self.datas.insert(data.page, data);
    }

    pub fn page_refresh(&mut self, page: usize) {
        self.datas.remove(&page);
        self.asked.remove(&page);
    }

    pub fn set_sizes(&mut self, start: usize, sizes: Vec<(f32, f32)>) {
        let at = self.center();
        self.anchored(at, |v| {
            for (i, s) in sizes.into_iter().enumerate() {
                if s.0 > 0.0
                    && s.1 > 0.0
                    && let Some(slot) = v.pages.get_mut(start + i)
                {
                    *slot = s;
                }
            }
        });
    }

    pub fn size_of(&self, page: usize) -> (f32, f32) {
        self.pages
            .get(page)
            .copied()
            .filter(|s| s.0 > 0.0 && s.1 > 0.0)
            .unwrap_or(self.fallback)
    }

    fn display_size(&self, page: usize) -> (f32, f32) {
        let s = self.size_of(page);
        if self.rot.is_multiple_of(2) {
            s
        } else {
            (s.1, s.0)
        }
    }

    fn center(&self) -> Point {
        Point::new(
            self.offset.0 + self.view.0 / 2.0,
            self.offset.1 + self.view.1 / 2.0,
        )
    }

    fn all_rows(&self) -> Vec<Row> {
        let n = self.pages.len();
        if !self.dual {
            return (0..n)
                .map(|i| Row {
                    a: Some(i),
                    b: None,
                    pair: false,
                })
                .collect();
        }
        let mut rows = Vec::with_capacity(n / 2 + 1);
        let mut i = 0;
        if self.first_single && n > 0 {
            rows.push(Row {
                a: None,
                b: Some(0),
                pair: true,
            });
            i = 1;
        }
        while i < n {
            rows.push(Row {
                a: Some(i),
                b: (i + 1 < n).then_some(i + 1),
                pair: true,
            });
            i += 2;
        }
        rows
    }

    fn row_index_of(&self, page: usize) -> usize {
        match self.mode {
            Mode::Single => 0,
            Mode::Continuous if !self.dual => page,
            Mode::Continuous if self.first_single => page.div_ceil(2),
            Mode::Continuous => page / 2,
        }
    }

    fn rebuild_rows(&mut self) {
        let all = self.all_rows();
        self.rows = match self.mode {
            Mode::Continuous => all,
            Mode::Single => {
                let idx = if !self.dual {
                    self.current
                } else if self.first_single {
                    self.current.div_ceil(2)
                } else {
                    self.current / 2
                };
                all.get(idx).copied().into_iter().collect()
            }
        };
    }

    fn reference(&self) -> ((f32, f32), (f32, f32)) {
        let mut maxw = 0.0f32;
        for r in &self.rows {
            maxw = maxw.max(self.row_width(r, 1.0));
        }
        let cur = self
            .rows
            .get(self.row_index_of(self.current))
            .map_or(0.0, |r| self.row_height(r, 1.0));
        let inner = if self.dual { self.gap } else { 0.0 };
        let view = (
            (self.view.0 - 2.0 * self.gap - inner).max(1.0),
            (self.view.1 - 2.0 * self.gap).max(1.0),
        );
        ((maxw.max(1.0), cur.max(1.0)), view)
    }

    fn slot_width(&self, page: Option<usize>, other: Option<usize>, z: f32) -> f32 {
        page.or(other)
            .map_or(0.0, |p| self.display_size(p).0 * PX_PER_PT * z)
    }

    fn row_width(&self, r: &Row, z: f32) -> f32 {
        let w0 = self.slot_width(r.a, r.b, z);
        if r.pair {
            w0 + self.slot_width(r.b, r.a, z) + self.gap
        } else {
            w0
        }
    }

    fn row_height(&self, r: &Row, z: f32) -> f32 {
        let h = |p: Option<usize>| p.map_or(0.0, |p| self.display_size(p).1 * PX_PER_PT * z);
        h(r.a).max(h(r.b))
    }

    fn relayout(&mut self) -> (f32, f32) {
        let (size, view) = self.reference();
        let z = self.zoom.resolve(size, view);
        let gap = if self.presenting { 0.0 } else { self.gap };
        let widths: Vec<f32> = self.rows.iter().map(|r| self.row_width(r, z)).collect();
        let maxw = widths.iter().copied().fold(0.0f32, f32::max);
        let content_w = maxw + 2.0 * gap;
        let avail = content_w.max(self.view.0);
        let mut y = gap;
        let mut geo = Vec::with_capacity(self.rows.len());
        for (r, w) in self.rows.iter().zip(&widths) {
            let h = self.row_height(r, z);
            let mut x = (avail - w) / 2.0;
            let mut slots = [None, None];
            let order = [(r.a, r.b), (r.b, r.a)];
            let count = if r.pair { 2 } else { 1 };
            for (k, (p, other)) in order.into_iter().take(count).enumerate() {
                let sw = self.slot_width(p, other, z);
                if let (Some(page), Some(cell)) = (p, slots.get_mut(k)) {
                    let (_, dh) = self.display_size(page);
                    let ph = dh * PX_PER_PT * z;
                    *cell = Some(Slot {
                        page,
                        b: Bounds::new(x, y, x + sw, y + ph),
                    });
                }
                x += sw + gap;
            }
            geo.push(RowGeo { y, h, slots });
            y += h + gap;
        }
        self.geo = geo;
        self.content = (content_w, y);
        self.content
    }

    fn page_bounds(&self, page: usize) -> Option<Bounds> {
        let g = self.geo.get(self.row_index_of(page))?;
        g.slots
            .iter()
            .flatten()
            .find(|s| s.page == page)
            .map(|s| s.b)
    }

    fn locate_loose(&self, at: Point) -> Option<(usize, f32, f32)> {
        let i = self
            .geo
            .partition_point(|g| g.y + g.h < at.y)
            .min(self.geo.len().saturating_sub(1));
        let g = self.geo.get(i)?;
        let slot = g.slots.iter().flatten().min_by(|a, b| {
            let da = (a.b.x0 - at.x).max(at.x - a.b.x1).max(0.0);
            let db = (b.b.x0 - at.x).max(at.x - b.b.x1).max(0.0);
            da.total_cmp(&db)
        })?;
        let fx = (at.x - slot.b.x0) / slot.b.w().max(1.0);
        let fy = (at.y - slot.b.y0) / slot.b.h().max(1.0);
        Some((slot.page, fx, fy))
    }

    fn anchored(&mut self, at: Point, f: impl FnOnce(&mut View)) {
        let key = self.locate_loose(at);
        f(self);
        self.rebuild_rows();
        self.relayout();
        if let Some((p, fx, fy)) = key
            && let Some(b) = self.page_bounds(p)
        {
            let to = Point::new(b.x0 + fx * b.w(), b.y0 + fy * b.h());
            self.pending = Some((at, to));
        }
    }

    fn jump_to(&mut self, x: f32, y: f32) {
        self.pending = Some((Point::new(self.offset.0, self.offset.1), Point::new(x, y)));
    }

    pub fn ready(&self) -> bool {
        self.view.0 > 0.0 && !self.geo.is_empty()
    }

    pub fn set_current(&mut self, page: usize) {
        self.current = page.min(self.pages.len().saturating_sub(1));
    }

    pub fn peek_page(&self, offset: (f32, f32)) -> usize {
        if self.mode == Mode::Single || self.geo.is_empty() {
            return self.current;
        }
        let probe = offset.1 + self.view.1 / FOCUS_THIRD;
        let i = self
            .geo
            .partition_point(|g| g.y + g.h < probe)
            .min(self.geo.len().saturating_sub(1));
        self.geo
            .get(i)
            .and_then(|g| g.slots.iter().flatten().next().map(|s| s.page))
            .unwrap_or(self.current)
    }

    pub fn goto(&mut self, page: usize) {
        let page = page.min(self.pages.len().saturating_sub(1));
        let changed = page != self.current;
        self.current = page;
        if self.mode == Mode::Single {
            self.rebuild_rows();
            self.relayout();
            self.jump_to(0.0, 0.0);
            return;
        }
        if changed || self.geo.is_empty() {
            self.relayout();
        }
        if let Some(b) = self.page_bounds(page) {
            self.jump_to(self.offset.0, (b.y0 - self.gap / 2.0).max(0.0));
        }
    }

    pub fn reveal(&mut self, page: usize, r: Rc4) {
        if self.mode == Mode::Single && page != self.current {
            self.current = page;
            self.rebuild_rows();
            self.relayout();
        } else if self.mode == Mode::Continuous {
            self.current = page;
        }
        let size = self.size_of(page);
        let Some(b) = self.page_bounds(page) else {
            return;
        };
        let k = PX_PER_PT * self.zoom.level();
        let (u0, v0) = to_display(self.rot, size, (r[0], r[1]));
        let (u1, v1) = to_display(self.rot, size, (r[2], r[3]));
        let (x0, y0, x1, y1) = (
            u0.min(u1) * k + b.x0,
            v0.min(v1) * k + b.y0,
            u0.max(u1) * k + b.x0,
            v0.max(v1) * k + b.y0,
        );
        let vx = self.view.0;
        let vy = self.view.1;
        let want_x = if x0 < self.offset.0 || x1 > self.offset.0 + vx {
            (x0 - vx / 4.0).max(0.0)
        } else {
            self.offset.0
        };
        let want_y = if y0 < self.offset.1 || y1 > self.offset.1 + vy {
            (y0 - vy / FOCUS_THIRD).max(0.0)
        } else {
            self.offset.1
        };
        self.jump_to(want_x, want_y);
    }

    pub fn configure(&mut self, mode: Mode, dual: bool, first_single: bool) {
        let at = self.center();
        let page = self.current;
        self.anchored(at, |v| {
            v.mode = mode;
            v.dual = dual;
            v.first_single = first_single;
            v.current = page;
        });
        if mode == Mode::Single {
            self.jump_to(0.0, 0.0);
        } else if let Some(b) = self.page_bounds(page) {
            self.jump_to(self.offset.0, (b.y0 - self.gap / 2.0).max(0.0));
        }
    }

    pub fn set_presenting(&mut self, on: bool) {
        self.presenting = on;
        self.relayout();
    }

    pub fn set_night(&mut self, on: bool) {
        self.night = on;
        self.visible.clear();
        self.inflight.clear();
    }

    pub fn rotate(&mut self, quarter_turns: i8) {
        let page = self.current;
        self.rot = (i16::from(self.rot) + i16::from(quarter_turns)).rem_euclid(4) as u8;
        self.rebuild_rows();
        self.relayout();
        self.visible.clear();
        self.inflight.clear();
        self.goto(page);
    }

    pub fn set_rotation(&mut self, rot: u8) {
        self.rot = rot % 4;
        self.rebuild_rows();
        self.relayout();
    }

    pub fn set_fit(&mut self, fit: Fit) {
        let at = self.center();
        self.anchored(at, |v| {
            v.zoom.set_fit(fit);
        });
    }

    pub fn zoom_step(&mut self, dir: i32) {
        let at = self.center();
        let level = self.zoom.next_step(dir);
        self.zoom_level(level, at);
    }

    fn zoom_level(&mut self, level: f32, at: Point) {
        self.anchored(at, |v| {
            let (size, view) = v.reference();
            v.zoom.zoom_to(level, size, view, (0.0, 0.0));
        });
    }

    pub fn set_hits(&mut self, page: usize, rects: Vec<Rc4>) {
        self.hits.insert(page, rects);
    }

    pub fn clear_hits(&mut self) {
        self.hits.clear();
        self.hit_focus = None;
    }

    pub fn focus_hit(&mut self, hit: Option<(usize, usize)>) {
        self.hit_focus = hit;
        if let Some((p, i)) = hit
            && let Some(r) = self.hits.get(&p).and_then(|v| v.get(i)).copied()
        {
            self.reveal(p, r);
        }
    }

    pub fn select_all_page(&mut self) {
        let page = self.current;
        let Some(d) = self.datas.get(&page) else {
            return;
        };
        let n: usize = d.lines.iter().map(|l| l.chars.len()).sum();
        if n > 0 {
            self.sel = Some(Sel {
                anchor: Pos { page, idx: 0 },
                head: Pos { page, idx: n - 1 },
            });
        }
    }

    pub fn clear_selection(&mut self) {
        self.sel = None;
    }

    pub fn has_selection(&self) -> bool {
        self.sel.is_some()
    }

    pub fn selected_text(&self) -> Option<String> {
        let (lo, hi) = self.sel?.ordered();
        let mut out = String::new();
        for page in lo.page..=hi.page {
            let Some(d) = self.datas.get(&page) else {
                continue;
            };
            let from = if page == lo.page { lo.idx } else { 0 };
            let to = if page == hi.page { hi.idx } else { usize::MAX };
            let mut base = 0;
            let mut started = false;
            for l in &d.lines {
                let end = base + l.chars.len();
                if end > from && base <= to {
                    if started || !out.is_empty() {
                        out.push('\n');
                    }
                    started = true;
                    for (k, c) in l.chars.iter().enumerate() {
                        let i = base + k;
                        if i >= from && i <= to {
                            out.push(c.ch);
                        }
                    }
                }
                base = end;
            }
        }
        (!out.is_empty()).then_some(out)
    }

    pub fn selection_rects(&self) -> Vec<(usize, Vec<Rc4>)> {
        let Some(sel) = self.sel else {
            return Vec::new();
        };
        let (lo, hi) = sel.ordered();
        (lo.page..=hi.page)
            .map(|p| (p, self.selection_page_rects(p)))
            .filter(|(_, r)| !r.is_empty())
            .collect()
    }

    fn selection_page_rects(&self, page: usize) -> Vec<Rc4> {
        let Some(sel) = self.sel else {
            return Vec::new();
        };
        let (lo, hi) = sel.ordered();
        let Some(d) = self.datas.get(&page) else {
            return Vec::new();
        };
        if page < lo.page || page > hi.page {
            return Vec::new();
        }
        let from = if page == lo.page { lo.idx } else { 0 };
        let to = if page == hi.page { hi.idx } else { usize::MAX };
        let mut out = Vec::new();
        let mut base = 0;
        for l in &d.lines {
            let mut u: Option<Rc4> = None;
            for (k, c) in l.chars.iter().enumerate() {
                let i = base + k;
                if i >= from && i <= to {
                    union(&mut u, c.rect);
                }
            }
            if let Some(r) = u {
                out.push(r);
            }
            base += l.chars.len();
        }
        out
    }

    fn to_dest(&self, page: usize, r: Rc4, dest: &PxRect) -> PxRect {
        let size = self.size_of(page);
        let (u0, v0) = to_display(self.rot, size, (r[0], r[1]));
        let (u1, v1) = to_display(self.rot, size, (r[2], r[3]));
        let (dw, dh) = self.display_size(page);
        let sx = dest.w() as f32 / dw.max(1.0);
        let sy = dest.h() as f32 / dh.max(1.0);
        PxRect::new(
            dest.x0 + px(u0.min(u1) * sx, 1.0),
            dest.y0 + px(v0.min(v1) * sy, 1.0),
            dest.x0 + px(u0.max(u1) * sx, 1.0),
            dest.y0 + px(v0.max(v1) * sy, 1.0),
        )
    }

    fn locate(&self, at: Point) -> Option<(usize, (f32, f32))> {
        let i = self.geo.partition_point(|g| g.y + g.h < at.y);
        let g = self.geo.get(i)?;
        let slot = g
            .slots
            .iter()
            .flatten()
            .find(|s| s.b.contains(at.x, at.y))?;
        let k = PX_PER_PT * self.zoom.level();
        let u = (at.x - slot.b.x0) / k;
        let v = (at.y - slot.b.y0) / k;
        Some((
            slot.page,
            from_display(self.rot, self.size_of(slot.page), (u, v)),
        ))
    }

    fn locate_near(&self, at: Point) -> Option<(usize, (f32, f32))> {
        let (p, fx, fy) = self.locate_loose(at)?;
        let (dw, dh) = self.display_size(p);
        Some((
            p,
            from_display(
                self.rot,
                self.size_of(p),
                (fx.clamp(0.0, 1.0) * dw, fy.clamp(0.0, 1.0) * dh),
            ),
        ))
    }

    fn hover_at(&mut self, page: usize, p: (f32, f32)) {
        self.hover_link = None;
        self.cursor = CursorShape::Default;
        let Some(d) = self.datas.get(&page) else {
            return;
        };
        if d.fields.iter().any(|f| inside(&f.rect, p.0, p.1)) {
            self.cursor = CursorShape::Pointer;
        } else if let Some(l) = d.links.iter().find(|l| inside(&l.rect, p.0, p.1)) {
            self.hover_link = Some(l.target.clone());
            self.cursor = CursorShape::Pointer;
        } else if d
            .marks
            .iter()
            .any(|m| m.kind == MarkKind::Note && inside(&m.rect, p.0, p.1))
        {
            self.cursor = CursorShape::Pointer;
        } else if d.lines.iter().any(|l| inside(&l.rect, p.0, p.1)) {
            self.cursor = CursorShape::Text;
        }
    }

    fn activate_at(&mut self, page: usize, p: (f32, f32)) -> bool {
        let Some(d) = self.datas.get(&page) else {
            return false;
        };
        if let Some(f) = d.fields.iter().find(|f| inside(&f.rect, p.0, p.1)) {
            self.action = Some(Action::Field {
                page,
                field: f.clone(),
            });
            return true;
        }
        if let Some(l) = d.links.iter().find(|l| inside(&l.rect, p.0, p.1)) {
            self.action = Some(Action::Link(l.target.clone()));
            return true;
        }
        if let Some((i, m)) = d
            .marks
            .iter()
            .enumerate()
            .find(|(_, m)| m.kind == MarkKind::Note && inside(&m.rect, p.0, p.1))
        {
            self.action = Some(Action::Mark {
                page,
                index: i,
                text: m.text.clone(),
            });
            return true;
        }
        false
    }

    fn press_select(&mut self, page: usize, p: (f32, f32), count: u8) {
        let Some(d) = self.datas.get(&page) else {
            self.sel = None;
            return;
        };
        let Some(idx) = hit_char(d, p.0, p.1) else {
            self.sel = None;
            return;
        };
        let (a, b) = match count {
            1 => (idx, idx),
            2 => word_span(d, idx).unwrap_or((idx, idx)),
            _ => line_span(d, idx).unwrap_or((idx, idx)),
        };
        self.sel = Some(Sel {
            anchor: Pos { page, idx: a },
            head: Pos { page, idx: b },
        });
    }

    fn wheel_zoom(&mut self, cx: &Cx<'_>, ev: &Input, at: Point) -> bool {
        let Input::Scroll { dy, steps120_y, .. } = ev else {
            return false;
        };
        let n = if *steps120_y != 0 {
            *steps120_y as f32 / 120.0
        } else {
            dy / (3.0 * cx.theme.metrics.control_h)
        };
        let level = self.zoom.level() * WHEEL_STEP.powf(-n);
        self.zoom_level(level, at);
        true
    }

    fn request_visible(&mut self, keys: Vec<TileKey>, pages: Vec<usize>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        if keys != self.visible {
            engine.bump();
            self.inflight.clear();
            self.visible = keys;
        }
        let epoch = engine.epoch();
        let missing: Vec<TileKey> = self
            .visible
            .iter()
            .copied()
            .filter(|k| !self.cache.contains(k) && !self.inflight.contains(k))
            .collect();
        for k in missing.into_iter().rev() {
            if engine.send(Request::Render { key: k, epoch }) {
                self.inflight.insert(k);
            }
        }
        for p in pages {
            if self.asked.insert(p) {
                engine.send(Request::Page(p));
            }
        }
    }
}

impl CanvasDelegate for View {
    fn content_size(&mut self, viewport: (f32, f32)) -> (f32, f32) {
        self.view = viewport;
        self.relayout()
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>, offset: (f32, f32)) {
        self.offset = offset;
        self.scale = cx.scale;
        self.view = (cx.bounds.w(), cx.bounds.h());
        let colors = cx.theme.tokens.colors.clone();
        let (current_hit, selected) = if cx.focused && cx.window_focused {
            (colors.selection, colors.selection)
        } else {
            (cx.theme.tokens.selection_quiet, cx.theme.tokens.selection_quiet)
        };
        let back = if self.presenting {
            Rgba::BLACK
        } else {
            colors.sunken
        };
        cx.painter.fill(cx.px, back);
        let origin = (cx.bounds.x0 - offset.0, cx.bounds.y0 - offset.1);
        let clip = cx.painter.clip();
        let first = self.geo.partition_point(|g| g.y + g.h < offset.1);
        let mut keys = Vec::new();
        let mut pages = Vec::new();
        let mut overlays: Vec<(usize, PxRect, Rgba, Rc4)> = Vec::new();
        let level = self.zoom.level();
        let bucket = bucket_for(level * PX_PER_PT * cx.scale);
        let sb = bucket_scale(bucket);
        let rot = self.rot;
        let night = self.night;
        for g in self.geo.iter().skip(first) {
            if g.y > offset.1 + self.view.1 {
                break;
            }
            for slot in g.slots.iter().flatten() {
                let dest = snap(slot.b.translate(origin.0, origin.1), cx.scale);
                let vis = dest.intersect(&clip);
                if vis.is_empty() || dest.w() <= 0 || dest.h() <= 0 {
                    continue;
                }
                pages.push(slot.page);
                cx.painter.fill(dest, colors.raised);
                let size = self.size_of(slot.page);
                let (wb, hb) = device_size(size, rot, sb);
                let fx = wb as f32 / dest.w() as f32;
                let fy = hb as f32 / dest.h() as f32;
                let tx_max = (wb + TILE - 1) / TILE;
                let ty_max = (hb + TILE - 1) / TILE;
                let tx0 = (((vis.x0 - dest.x0) as f32 * fx / TILE as f32).floor() as i32)
                    .clamp(0, tx_max - 1);
                let tx1 = (((vis.x1 - dest.x0) as f32 * fx / TILE as f32).ceil() as i32)
                    .clamp(tx0 + 1, tx_max);
                let ty0 = (((vis.y0 - dest.y0) as f32 * fy / TILE as f32).floor() as i32)
                    .clamp(0, ty_max - 1);
                let ty1 = (((vis.y1 - dest.y0) as f32 * fy / TILE as f32).ceil() as i32)
                    .clamp(ty0 + 1, ty_max);
                for ty in ty0..ty1 {
                    for tx in tx0..tx1 {
                        let key = TileKey {
                            page: slot.page as u32,
                            bucket,
                            rot,
                            night,
                            tx: tx as u16,
                            ty: ty as u16,
                        };
                        keys.push(key);
                        let Some(img) = self.cache.get(&key).cloned() else {
                            continue;
                        };
                        let (sx0, sy0) = (tx * TILE, ty * TILE);
                        let (sx1, sy1) = ((sx0 + TILE).min(wb), (sy0 + TILE).min(hb));
                        let r = PxRect::new(
                            dest.x0 + px(sx0 as f32 / fx, 1.0),
                            dest.y0 + px(sy0 as f32 / fy, 1.0),
                            dest.x0 + px(sx1 as f32 / fx, 1.0),
                            dest.y0 + px(sy1 as f32 / fy, 1.0),
                        );
                        cx.painter.image_nearest(&img, r, None);
                    }
                }
                if let Some(hs) = self.hits.get(&slot.page) {
                    for (i, r) in hs.iter().enumerate() {
                        let current = self.hit_focus == Some((slot.page, i));
                        let (c, a) = if current {
                            (current_hit, CURRENT_ALPHA)
                        } else {
                            (colors.warning, HIT_ALPHA)
                        };
                        overlays.push((slot.page, dest, c.with_alpha(a), *r));
                    }
                }
                for r in self.selection_page_rects(slot.page) {
                    overlays.push((
                        slot.page,
                        dest,
                        selected.with_alpha(SELECT_ALPHA),
                        r,
                    ));
                }
            }
        }
        for (page, dest, color, r) in overlays {
            let rect = self.to_dest(page, r, &dest);
            cx.painter.fill(rect, color);
        }
        self.request_visible(keys, pages);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input, at: Option<Point>) -> bool {
        if !self.is_open() {
            return false;
        }
        match (ev, at) {
            (Input::Scroll { .. }, Some(at)) if cx.mods.ctrl => self.wheel_zoom(cx, ev, at),
            (
                Input::Press {
                    button: BUTTON_LEFT,
                    count,
                    ..
                },
                Some(at),
            ) => {
                self.dragging = false;
                self.moved = false;
                match self.locate(at) {
                    Some((page, p)) => {
                        self.press_select(page, p, *count);
                        self.dragging = *count == 1;
                        true
                    }
                    None => {
                        self.sel = None;
                        true
                    }
                }
            }
            (
                Input::Press {
                    button: BUTTON_RIGHT,
                    x,
                    y,
                    ..
                },
                Some(at),
            ) => {
                self.context = self.locate(at).map(|(page, p)| {
                    let mark = self
                        .datas
                        .get(&page)
                        .and_then(|d| d.marks.iter().position(|m| inside(&m.rect, p.0, p.1)));
                    Context { page, at: p, mark }
                });
                cx.emit(Event::RowContext(cx.id, None, Point::new(*x, *y)));
                true
            }
            (Input::PointerMove { .. }, Some(at)) => {
                if self.dragging {
                    if let Some((page, p)) = self.locate_near(at)
                        && let Some(d) = self.datas.get(&page)
                        && let Some(idx) = hit_char(d, p.0, p.1)
                        && let Some(sel) = &mut self.sel
                    {
                        let head = Pos { page, idx };
                        if head != sel.head {
                            sel.head = head;
                            self.moved = true;
                        }
                    }
                    return true;
                }
                match self.locate(at) {
                    Some((page, p)) => self.hover_at(page, p),
                    None => {
                        self.hover_link = None;
                        self.cursor = CursorShape::Default;
                    }
                }
                false
            }
            (
                Input::Release {
                    button: BUTTON_LEFT,
                    ..
                },
                Some(at),
            ) => {
                let was = self.dragging;
                self.dragging = false;
                if was && !self.moved {
                    self.sel = None;
                    if self.presenting {
                        cx.emit(Event::Activated(cx.id, ADVANCE));
                    } else if let Some((page, p)) = self.locate(at)
                        && self.activate_at(page, p)
                    {
                        cx.emit(Event::Activated(cx.id, ACTIVATED));
                    }
                }
                was
            }
            _ => false,
        }
    }

    fn anchor(&mut self) -> Option<(Point, Point)> {
        self.pending.take()
    }

    fn cursor(&self, _at: Point) -> CursorShape {
        self.cursor
    }
}
