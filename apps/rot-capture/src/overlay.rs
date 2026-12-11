use std::cell::RefCell;
use std::rc::Rc;

use rot_core::config::{LayerTexts, Loaded};
use rot_ui::Metrics;
use rot_ui::standard::Component;
use rot_ui::{
    Anchor, BUTTON_LEFT, BUTTON_RIGHT, Bounds, CursorShape, Cx, Event, Extent, Host, Id, Input,
    KeyboardMode, Layer, LayerSpec, Layout, Message, MultiApp, OutputEvent, PaintCx, PxRect, Rgba,
    SurfaceId, TextRole, Tokens, Ui, Waker, Widget, WindowSpec,
};

use crate::config::Config;
use crate::desk::{Rect, Screen, Win};

const DIM: f64 = 0.55;
const LOUPE_CELLS: i32 = 11;
const NAMESPACE: &str = "rot-capture";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Shot,
    Record,
    Pick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Region,
    Window,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Picked {
    Area(Rect),
    Window(Win),
    Screen(String),
    Color([u8; 4]),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub picked: Picked,
    pub copy_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    anchor: (f64, f64),
    moved: bool,
}

pub struct Model {
    screens: Vec<Screen>,
    windows: Vec<Win>,
    purpose: Purpose,
    mode: Mode,
    pointer: Option<(f64, f64)>,
    drag: Option<Drag>,
    sel: Option<Rect>,
    loupe: bool,
    done: Option<Outcome>,
    cancelled: bool,
}

impl Model {
    pub fn new(
        screens: Vec<Screen>,
        mut windows: Vec<Win>,
        purpose: Purpose,
        mode: Mode,
        loupe: bool,
    ) -> Model {
        windows.sort_by_key(|w| std::cmp::Reverse(w.stack));
        Model {
            screens,
            windows,
            purpose,
            mode: if purpose == Purpose::Pick {
                Mode::Region
            } else {
                mode
            },
            pointer: None,
            drag: None,
            sel: None,
            loupe: loupe || purpose == Purpose::Pick,
            done: None,
            cancelled: false,
        }
    }

    fn screen_at(&self, x: f64, y: f64) -> Option<&Screen> {
        self.screens.iter().find(|s| s.area.contains(x, y))
    }

    fn window_at(&self, x: f64, y: f64) -> Option<&Win> {
        self.windows.iter().find(|w| w.area.contains(x, y))
    }

    fn snap(&self, x: f64, y: f64) -> (f64, f64) {
        self.screen_at(x, y).map_or((x, y), |s| s.snap(x, y))
    }

    fn step(&self) -> f64 {
        self.pointer
            .and_then(|(x, y)| self.screen_at(x, y))
            .map_or(1.0, |s| 1.0 / s.scale())
    }

    fn hovered(&self) -> Option<&Win> {
        let (x, y) = self.pointer?;
        self.window_at(x, y)
    }

    fn target(&self) -> Option<Rect> {
        match self.mode {
            Mode::Region => self.sel,
            Mode::Window => self.hovered().map(|w| w.area),
        }
    }

    fn color_at_pointer(&self) -> Option<[u8; 4]> {
        let (x, y) = self.pointer?;
        let s = self.screen_at(x, y)?;
        let (px, py) = s.to_pixel(x, y);
        s.pixel(u32::try_from(px).ok()?, u32::try_from(py).ok()?)
    }

    fn pointer_screen(&self) -> Option<String> {
        let (x, y) = self.pointer?;
        self.screen_at(x, y).map(|s| s.name.clone())
    }

    fn finish(&mut self, copy_only: bool) {
        let picked = match self.purpose {
            Purpose::Pick => self.color_at_pointer().map(Picked::Color),
            _ => match self.mode {
                Mode::Region => match self.sel {
                    Some(r) if !r.is_empty() => Some(Picked::Area(r)),
                    _ => self.pointer_screen().map(Picked::Screen),
                },
                Mode::Window => match self.hovered() {
                    Some(w) => Some(Picked::Window(w.clone())),
                    None => self.pointer_screen().map(Picked::Screen),
                },
            },
        };
        match picked {
            Some(picked) => self.done = Some(Outcome { picked, copy_only }),
            None => self.cancelled = true,
        }
    }

    fn pointer_to(&mut self, x: f64, y: f64) {
        let p = self.snap(x, y);
        self.pointer = Some(p);
        if let Some(d) = self.drag.as_mut() {
            let (ax, ay) = d.anchor;
            if (p.0 - ax).abs() > 0.0 || (p.1 - ay).abs() > 0.0 {
                d.moved = true;
            }
            let step = self.step();
            let r = Rect::new(
                ax.min(p.0),
                ay.min(p.1),
                (ax - p.0).abs() + step,
                (ay - p.1).abs() + step,
            );
            self.sel = Some(r);
        }
    }

    fn press(&mut self, x: f64, y: f64) -> bool {
        self.pointer_to(x, y);
        if self.purpose == Purpose::Pick {
            self.finish(false);
            return true;
        }
        match self.mode {
            Mode::Window => {
                self.finish(false);
                true
            }
            Mode::Region => {
                let p = self.snap(x, y);
                if self.sel.is_some_and(|r| r.contains(p.0, p.1)) {
                    self.drag = None;
                    self.finish(false);
                    return true;
                }
                self.sel = None;
                self.drag = Some(Drag {
                    anchor: p,
                    moved: false,
                });
                false
            }
        }
    }

    fn release(&mut self, x: f64, y: f64) {
        self.pointer_to(x, y);
        if let Some(d) = self.drag.take()
            && !d.moved
        {
            self.sel = None;
        }
    }

    fn command(&mut self, name: &str) -> bool {
        let step = self.step();
        let (dx, dy) = match name {
            "move_left" => (-step, 0.0),
            "move_right" => (step, 0.0),
            "move_up" => (0.0, -step),
            "move_down" => (0.0, step),
            _ => (0.0, 0.0),
        };
        let (dw, dh) = match name {
            "narrow" => (-step, 0.0),
            "widen" => (step, 0.0),
            "shorten" => (0.0, -step),
            "lengthen" => (0.0, step),
            _ => (0.0, 0.0),
        };
        match name {
            "accept" => self.finish(false),
            "copy_only" => self.finish(true),
            "cancel" => self.cancelled = true,
            "toggle_mode" if self.purpose != Purpose::Pick => {
                self.mode = match self.mode {
                    Mode::Region => Mode::Window,
                    Mode::Window => Mode::Region,
                };
                self.drag = None;
            }
            "toggle_loupe" => self.loupe = !self.loupe,
            "move_left" | "move_right" | "move_up" | "move_down" => match self.sel.as_mut() {
                Some(r) if self.mode == Mode::Region => {
                    r.x += dx;
                    r.y += dy;
                }
                _ => {
                    let (x, y) = self.pointer.unwrap_or_else(|| self.center());
                    self.pointer = Some(self.snap(x + dx, y + dy));
                }
            },
            "narrow" | "widen" | "shorten" | "lengthen" if self.mode == Mode::Region => {
                let (x, y) = self.pointer.unwrap_or_else(|| self.center());
                let r = self.sel.get_or_insert(Rect::new(x, y, step, step));
                r.w = (r.w + dw).max(step);
                r.h = (r.h + dh).max(step);
            }
            _ => return false,
        }
        true
    }

    fn center(&self) -> (f64, f64) {
        self.screens.first().map_or((0.0, 0.0), |s| {
            (s.area.x + s.area.w / 2.0, s.area.y + s.area.h / 2.0)
        })
    }

    fn finished(&self) -> bool {
        self.done.is_some() || self.cancelled
    }
}

pub struct Board {
    model: Rc<RefCell<Model>>,
    screen: usize,
    shown: Vec<Bounds>,
}

struct Scene {
    hole: Option<Rect>,
    pointer: Option<(f64, f64)>,
    panel: Option<Rect>,
}

fn scene(model: &Model, s: &Screen, m: &Metrics) -> Scene {
    let pointer = model
        .pointer
        .filter(|(x, y)| s.area.contains(*x, *y))
        .map(|(x, y)| (x - s.area.x, y - s.area.y));
    let panel = pointer.map(|(lx, ly)| {
        let (pw, ph, _) = panel_size(m, model.loupe);
        let gap = f64::from(m.md);
        let mut x = lx + gap;
        let mut y = ly + gap;
        if x + pw > s.area.w {
            x = lx - gap - pw;
        }
        if y + ph > s.area.h {
            y = ly - gap - ph;
        }
        Rect::new(x.max(0.0), y.max(0.0), pw, ph)
    });
    Scene {
        hole: model.target().map(|r| local(r, s)),
        pointer,
        panel,
    }
}

impl Scene {
    fn damage(&self, s: &Screen, m: &Metrics) -> Vec<Bounds> {
        let grow = f64::from(m.border) * 2.0;
        let mut out = Vec::new();
        if let Some(h) = self.hole {
            out.push(bounds(Rect::new(
                h.x - grow,
                h.y - grow,
                h.w + grow * 2.0,
                h.h + grow * 2.0,
            )));
        }
        if let Some((lx, ly)) = self.pointer {
            out.push(bounds(Rect::new(lx - grow, 0.0, grow * 3.0, s.area.h)));
            out.push(bounds(Rect::new(0.0, ly - grow, s.area.w, grow * 3.0)));
        }
        if let Some(p) = self.panel {
            out.push(bounds(p));
        }
        out
    }
}

impl Board {
    fn origin(&self) -> (f64, f64) {
        self.model
            .borrow()
            .screens
            .get(self.screen)
            .map_or((0.0, 0.0), |s| (s.area.x, s.area.y))
    }

    fn global(&self, x: f32, y: f32) -> (f64, f64) {
        let (ox, oy) = self.origin();
        (ox + f64::from(x), oy + f64::from(y))
    }

    fn rescene(&mut self, m: &Metrics) -> Vec<Bounds> {
        let fresh = {
            let model = self.model.borrow();
            model
                .screens
                .get(self.screen)
                .map(|s| scene(&model, s, m).damage(s, m))
                .unwrap_or_default()
        };
        let mut all = std::mem::replace(&mut self.shown, fresh.clone());
        all.extend(fresh);
        all
    }
}

fn local(r: Rect, s: &Screen) -> Rect {
    Rect::new(r.x - s.area.x, r.y - s.area.y, r.w, r.h)
}

fn to_px(r: Rect, scale: f64) -> PxRect {
    PxRect::new(
        rot_base::px(r.x, scale),
        rot_base::px(r.y, scale),
        rot_base::px(r.right(), scale),
        rot_base::px(r.bottom(), scale),
    )
}

fn bounds(r: Rect) -> Bounds {
    Bounds::new(r.x as f32, r.y as f32, r.right() as f32, r.bottom() as f32)
}

fn rgba([r, g, b, _]: [u8; 4]) -> Rgba {
    Rgba::rgb(r, g, b)
}

impl Widget for Board {
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let model = self.model.borrow();
        let Some(s) = model.screens.get(self.screen) else {
            return;
        };
        let scale = s.scale();
        let m = cx.theme.metrics;
        let colors = cx.theme.tokens.colors.clone();
        let sc = scene(&model, s, &m);
        let full = PxRect::new(0, 0, s.image.width() as i32, s.image.height() as i32);
        cx.painter.image(&s.image, full, None);
        let dim = Rgba {
            a: Rgba::quantize(255.0 * DIM),
            ..colors.background
        };
        let line = cx.line(m.border).max(1);
        match sc.hole.map(|h| to_px(h, scale)) {
            Some(h) => {
                cx.painter.fill(PxRect::new(0, 0, full.x1, h.y0), dim);
                cx.painter.fill(PxRect::new(0, h.y1, full.x1, full.y1), dim);
                cx.painter.fill(PxRect::new(0, h.y0, h.x0, h.y1), dim);
                cx.painter.fill(PxRect::new(h.x1, h.y0, full.x1, h.y1), dim);
                cx.painter.frame(
                    PxRect::new(h.x0 - line, h.y0 - line, h.x1 + line, h.y1 + line),
                    line,
                    colors.focused,
                );
            }
            None => cx.painter.fill(full, dim),
        }
        if let Some((lx, ly)) = sc.pointer {
            let (cx0, cy0) = (rot_base::px(lx, scale), rot_base::px(ly, scale));
            cx.painter
                .fill(PxRect::new(cx0, 0, cx0 + line, full.y1), colors.focused);
            cx.painter
                .fill(PxRect::new(0, cy0, full.x1, cy0 + line), colors.focused);
            if let Some(panel) = sc.panel {
                paint_panel(cx, &model, s, (lx, ly), panel);
            }
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerMove { x, y } => {
                let (gx, gy) = self.global(*x, *y);
                self.model.borrow_mut().pointer_to(gx, gy);
                cx.emit(Event::Changed(cx.id));
                true
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                let (gx, gy) = self.global(*x, *y);
                self.model.borrow_mut().press(gx, gy);
                cx.emit(Event::Changed(cx.id));
                true
            }
            Input::Press {
                button: BUTTON_RIGHT,
                ..
            } => {
                self.model.borrow_mut().cancelled = true;
                cx.emit(Event::Changed(cx.id));
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                let (gx, gy) = self.global(*x, *y);
                self.model.borrow_mut().release(gx, gy);
                cx.emit(Event::Changed(cx.id));
                true
            }
            _ => false,
        }
    }

    fn claims_press(&self, _button: u32) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        CursorShape::Crosshair
    }
}

fn panel_size(m: &Metrics, loupe: bool) -> (f64, f64, f64) {
    let cell = f64::from(m.sm);
    let side = if loupe {
        cell * f64::from(LOUPE_CELLS)
    } else {
        0.0
    };
    let text_h = f64::from(m.control_h) * 2.0;
    let w = side.max(f64::from(m.form_control_w));
    (
        w + f64::from(m.xs) * 2.0,
        side + text_h + f64::from(m.xs) * 2.0,
        cell,
    )
}

fn paint_panel(cx: &mut PaintCx<'_, '_>, model: &Model, s: &Screen, at: (f64, f64), panel: Rect) {
    let (lx, ly) = at;
    let scale = s.scale();
    let m = cx.theme.metrics;
    let colors = cx.theme.tokens.colors.clone();
    let (_, _, cell) = panel_size(&m, model.loupe);
    let ppx = to_px(panel, scale);
    let line = cx.line(m.border).max(1);
    cx.painter.fill(ppx, colors.surface);
    cx.painter.frame(ppx, line, colors.separator);
    let pad = f64::from(m.xs);
    let (gx, gy) = (lx + s.area.x, ly + s.area.y);
    let (cpx, cpy) = s.to_pixel(gx, gy);
    let mut text_top = panel.y + pad;
    if model.loupe {
        let half = i64::from(LOUPE_CELLS / 2);
        let left = panel.x + pad + (panel.w - pad * 2.0 - cell * f64::from(LOUPE_CELLS)) / 2.0;
        for j in 0..i64::from(LOUPE_CELLS) {
            for i in 0..i64::from(LOUPE_CELLS) {
                let (sx, sy) = (cpx + i - half, cpy + j - half);
                let c = u32::try_from(sx)
                    .ok()
                    .zip(u32::try_from(sy).ok())
                    .and_then(|(sx, sy)| s.pixel(sx, sy))
                    .map_or(colors.sunken, rgba);
                let r = Rect::new(
                    left + i as f64 * cell,
                    text_top + j as f64 * cell,
                    cell,
                    cell,
                );
                cx.painter.fill(to_px(r, scale), c);
            }
        }
        let centre = Rect::new(
            left + half as f64 * cell,
            text_top + half as f64 * cell,
            cell,
            cell,
        );
        cx.painter.frame(to_px(centre, scale), line, colors.focused);
        text_top += cell * f64::from(LOUPE_CELLS);
    }
    let first = format!("{cpx}, {cpy}");
    let second = match model.purpose {
        Purpose::Pick => u32::try_from(cpx)
            .ok()
            .zip(u32::try_from(cpy).ok())
            .and_then(|(x, y)| s.pixel(x, y))
            .map(|p| rgba(p).hex())
            .unwrap_or_default(),
        _ => match model.target() {
            Some(r) => {
                let sc = model.screen_at(r.x, r.y).map_or(scale, Screen::scale);
                format!("{} × {}", rot_base::px(r.w, sc), rot_base::px(r.h, sc))
            }
            None => match model.mode {
                Mode::Region => "Drag an area · Space: windows".to_string(),
                Mode::Window => "Click a window · Space: area".to_string(),
            },
        },
    };
    let style = cx.theme.role_style(TextRole::Mono).clone();
    let fs = cx.scale;
    for (k, text) in [first, second].iter().enumerate() {
        let l = cx.text.layout(text, &style, None, fs);
        let row = text_top + k as f64 * f64::from(m.control_h);
        let ty = row + (f64::from(m.control_h) - f64::from(l.height())) / 2.0;
        let tx = panel.x + pad;
        cx.painter.text(
            cx.text,
            &l,
            rot_base::px(tx, scale) as f32,
            rot_base::px(ty, scale) as f32,
            colors.text,
        );
    }
}

pub type Chosen = Rc<RefCell<Result<Option<Outcome>, String>>>;

struct Shown;

pub struct Picker {
    model: Rc<RefCell<Model>>,
    tokens: Tokens,
    component: Component,
    keys: rot_ui::KeyMap,
    boards: Vec<(SurfaceId, Id<Board>)>,
    out: Chosen,
}

impl Picker {
    pub fn new(
        model: Model,
        loaded: Loaded<Config>,
        component: Component,
        tokens: Tokens,
        out: Chosen,
    ) -> Picker {
        Picker {
            model: Rc::new(RefCell::new(model)),
            tokens,
            component,
            keys: loaded.value.keys,
            boards: Vec::new(),
            out,
        }
    }

    fn open(&mut self, host: &mut Host<'_>, info: &rot_ui::OutputInfo) {
        let Some(name) = info.name.clone() else {
            return;
        };
        let Some(index) = self
            .model
            .borrow()
            .screens
            .iter()
            .position(|s| s.name == name)
        else {
            return;
        };
        let mut ui = Ui::new(&self.tokens);
        for p in self.component.bind(&mut ui, &self.keys) {
            eprintln!("rot-capture: {p}");
        }
        let root = ui.root();
        let board = ui.add(
            root,
            Board {
                model: self.model.clone(),
                screen: index,
                shown: Vec::new(),
            },
            Layout::column().grow(1.0),
        );
        let spec = WindowSpec::layer(
            "Capture",
            LayerSpec {
                namespace: NAMESPACE.into(),
                layer: Layer::Overlay,
                anchor: Anchor {
                    top: true,
                    bottom: true,
                    left: true,
                    right: true,
                },
                width: Extent::Px(0),
                height: Extent::Px(0),
                margin_top: Extent::Px(0),
                margin_right: 0,
                margin_bottom: 0,
                margin_left: 0,
                keyboard: KeyboardMode::Exclusive,
                exclusive_zone: -1,
                opaque: true,
            },
        );
        match host.open(spec, Some(info.id), ui) {
            Ok(id) => self.boards.push((id, board)),
            Err(e) => eprintln!("rot-capture: cannot show the picker on {name}: {e:#}"),
        }
    }

    fn refresh(&mut self, host: &mut Host<'_>) {
        if self.model.borrow().finished() {
            let mut m = self.model.borrow_mut();
            *self.out.borrow_mut() = Ok(m.done.take());
            drop(m);
            for (id, _) in &self.boards {
                host.close(*id);
            }
            host.quit();
            return;
        }
        for (id, board) in &self.boards {
            let Some(ui) = host.ui(*id) else {
                continue;
            };
            let m = ui.theme().metrics;
            let dirty = ui
                .get_mut_quiet(*board)
                .map(|b| b.rescene(&m))
                .unwrap_or_default();
            for b in dirty {
                ui.damage_region(b);
            }
        }
    }
}

impl Picker {
    fn fail(&mut self, host: &mut Host<'_>, why: &str) {
        *self.out.borrow_mut() = Err(why.to_string());
        host.quit();
    }
}

impl MultiApp for Picker {
    fn start(&mut self, _host: &mut Host<'_>, waker: Waker) {
        waker.send(Shown);
    }

    fn message(&mut self, host: &mut Host<'_>, msg: Message) {
        if msg.is::<Shown>() && self.boards.is_empty() {
            self.fail(host, "the picker could not open on any screen");
        }
    }

    fn output(&mut self, host: &mut Host<'_>, ev: OutputEvent) {
        if let OutputEvent::Added(info) = ev {
            self.open(host, &info);
        }
    }

    fn event(&mut self, host: &mut Host<'_>, _surface: SurfaceId, e: Event) {
        match e {
            Event::Changed(_) => {}
            Event::Command(c) => {
                if !self.model.borrow_mut().command(&c) {
                    return;
                }
            }
            Event::Cancel | Event::CloseRequested => self.model.borrow_mut().cancelled = true,
            _ => return,
        }
        self.refresh(host);
    }

    fn surface_closed(&mut self, host: &mut Host<'_>, surface: SurfaceId) {
        self.boards.retain(|(id, _)| *id != surface);
        if self.boards.is_empty() {
            self.fail(host, "the compositor closed the picker");
        }
    }

    fn theme_changed(&mut self, host: &mut Host<'_>, tokens: &Tokens) {
        self.tokens = tokens.clone();
        for (id, _) in &self.boards {
            if let Some(ui) = host.ui(*id) {
                ui.set_tokens(tokens);
            }
        }
    }

    fn config_changed(&mut self, _host: &mut Host<'_>, _text: LayerTexts) {}
}
