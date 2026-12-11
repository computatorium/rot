use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::solid::SolidColorRenderElement;
use smithay::backend::renderer::element::surface::{
    WaylandSurfaceRenderElement, render_elements_from_surface_tree,
};
use smithay::backend::renderer::element::utils::RescaleRenderElement;
use smithay::backend::renderer::element::{AsRenderElements, Element, Id, Kind};
use smithay::backend::renderer::utils::CommitCounter;
use smithay::backend::renderer::{ImportAll, ImportMem, Renderer, Texture};
use smithay::desktop::layer_map_for_output;
use smithay::input::pointer::{CursorImageStatus, CursorImageSurfaceData};
use smithay::output::Output;
use smithay::reexports::wayland_server::Resource;
use smithay::render_elements;
use smithay::utils::{Physical, Point, Rectangle, Scale};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::wlr_layer::Layer;

use smithay::wayland::seat::WaylandFocus;

use crate::state::Core;
use crate::theme::{BLANK, Color};
use crate::titles::Spec;
use crate::wm::Frame;

render_elements! {
    pub RotElement<R> where R: ImportAll + ImportMem;
    Surface=WaylandSurfaceRenderElement<R>,
    Solid=SolidColorRenderElement,
    Memory=MemoryRenderBufferRenderElement<R>,
    SurfaceZoom=RescaleRenderElement<WaylandSurfaceRenderElement<R>>,
    SolidZoom=RescaleRenderElement<SolidColorRenderElement>,
    MemoryZoom=RescaleRenderElement<MemoryRenderBufferRenderElement<R>>,
}

pub trait RotRenderer: Renderer + ImportAll + ImportMem<TextureId = Self::Tex> {
    type Tex: Texture + Clone + Send + 'static;
}

impl<R> RotRenderer for R
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Texture + Clone + Send + 'static,
{
    type Tex = R::TextureId;
}

impl<R: Renderer> std::fmt::Debug for RotElement<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RotElement::Surface(_) => f.write_str("Surface"),
            RotElement::Solid(_) => f.write_str("Solid"),
            RotElement::Memory(_) => f.write_str("Memory"),
            RotElement::SurfaceZoom(_) => f.write_str("SurfaceZoom"),
            RotElement::SolidZoom(_) => f.write_str("SolidZoom"),
            RotElement::MemoryZoom(_) => f.write_str("MemoryZoom"),
            RotElement::_GenericCatcher(_) => f.write_str("_"),
        }
    }
}

pub struct BorderIds {
    focused: [Id; 8],
    unfocused: [Id; 8],
    urgent: [Id; 8],
    inactive: [Id; 8],
}

impl Default for BorderIds {
    fn default() -> Self {
        BorderIds {
            focused: std::array::from_fn(|_| Id::new()),
            unfocused: std::array::from_fn(|_| Id::new()),
            urgent: std::array::from_fn(|_| Id::new()),
            inactive: std::array::from_fn(|_| Id::new()),
        }
    }
}

#[derive(Clone)]
pub struct OutputIds {
    pub background: Id,
    pub lock_blank: Id,
}

impl Default for OutputIds {
    fn default() -> Self {
        OutputIds {
            background: Id::new(),
            lock_blank: Id::new(),
        }
    }
}

fn solid<R: RotRenderer>(
    id: &Id,
    r: Rectangle<i32, Physical>,
    commit: CommitCounter,
    color: Color,
) -> RotElement<R> {
    RotElement::Solid(SolidColorRenderElement::new(
        id.clone(),
        r,
        commit,
        color,
        Kind::Unspecified,
    ))
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Physical> {
    Rectangle::new((x, y).into(), (w.max(0), h.max(0)).into())
}

fn bevel_px(scale: f64) -> i32 {
    rot_base::line_px(1.0, scale as f32).max(1)
}

pub type Pieces = ([(usize, Rectangle<i32, Physical>, Color); 8], usize);

pub fn border_pieces(
    r: Rectangle<i32, Physical>,
    b: i32,
    bevel: i32,
    ring: Color,
    light: Color,
    dark: Color,
) -> Pieces {
    let (x, y, w, h) = (r.loc.x, r.loc.y, r.size.w, r.size.h);
    let mut v = [(0, Rectangle::default(), ring); 8];
    let mut n = 0;
    let mut push = |p: (usize, Rectangle<i32, Physical>, Color)| {
        if p.1.size.w > 0
            && p.1.size.h > 0
            && let Some(slot) = v.get_mut(n)
        {
            *slot = p;
            n += 1;
        }
    };
    let (rx, ry, rw, rh, rb) = if b >= 3 * bevel {
        push((0, rect(x, y, w - bevel, bevel), light));
        push((1, rect(x, y + bevel, bevel, h - 2 * bevel), light));
        push((2, rect(x, y + h - bevel, w, bevel), dark));
        push((3, rect(x + w - bevel, y, bevel, h - bevel), dark));
        (
            x + bevel,
            y + bevel,
            w - 2 * bevel,
            h - 2 * bevel,
            b - bevel,
        )
    } else {
        (x, y, w, h, b)
    };
    push((4, rect(rx, ry, rw, rb), ring));
    push((5, rect(rx, ry + rh - rb, rw, rb), ring));
    push((6, rect(rx, ry + rb, rb, rh - 2 * rb), ring));
    push((7, rect(rx + rw - rb, ry + rb, rb, rh - 2 * rb), ring));
    (v, n)
}

fn surface_has_buffer(
    s: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
) -> bool {
    smithay::backend::renderer::utils::with_renderer_surface_state(s, |st| st.buffer().is_some())
        .unwrap_or(false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Screen,
    Capture,
}

impl Scene {
    fn shows(
        self,
        surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    ) -> bool {
        self == Scene::Screen || !crate::protocols::protected_surface(surface)
    }

    fn unprotected(self) -> Option<bool> {
        match self {
            Scene::Screen => None,
            Scene::Capture => Some(false),
        }
    }
}

fn window_elements<R: RotRenderer>(
    c: &mut Core,
    renderer: &mut R,
    out: &mut Vec<RotElement<R>>,
    f: &Frame,
    scale: Scale<f64>,
    scene: Scene,
) {
    let Some(w) = c.windows.get(&f.id) else {
        return;
    };
    let Some(surface) = w.wl_surface() else {
        return;
    };
    if !surface_has_buffer(&surface) || !scene.shows(&surface) {
        return;
    }
    let geo = w.geometry();
    let origin = Point::<i32, Physical>::from((f.content.x, f.content.y));
    let loc = origin - geo.loc.to_physical_precise_round(scale);
    out.extend(
        AsRenderElements::<R>::render_elements::<WaylandSurfaceRenderElement<R>>(
            w, renderer, loc, scale, f.opacity,
        )
        .into_iter()
        .map(RotElement::Surface),
    );
    if f.border > 0
        && let Some(ids) = c.border_ids.get(&f.id)
    {
        let size: smithay::utils::Size<i32, Physical> = geo.size.to_physical_precise_round(scale);
        let (cw, ch) = (
            size.w.min(f.content.w).max(1),
            size.h.min(f.content.h).max(1),
        );
        let b = f.border;
        let outer = rect(f.content.x - b, f.content.y - b, cw + 2 * b, ch + 2 * b);
        let urgent = c.wm.state.window(f.id).is_some_and(|w| w.urgent);
        let (ring, set) = if f.focused {
            (c.colors.focused, &ids.focused)
        } else if urgent {
            (c.colors.urgent, &ids.urgent)
        } else {
            (c.colors.unfocused, &ids.unfocused)
        };
        let (pieces, n) = border_pieces(
            outer,
            b,
            bevel_px(scale.x),
            ring,
            c.colors.bevel_light,
            c.colors.bevel_dark,
        );
        for (i, r, col) in pieces.iter().take(n) {
            if let Some(id) = set.get(*i) {
                out.push(solid(id, *r, c.theme_commit, *col));
            }
        }
    }
}

fn header_elements<R: RotRenderer>(
    c: &mut Core,
    renderer: &mut R,
    out: &mut Vec<RotElement<R>>,
    output_id: rot_layout::OutputId,
    scale: f64,
) {
    let focused = c.wm.state.focused();
    for i in 0..c.headers.len() {
        let Some(&(o, h)) = c.headers.get(i) else {
            break;
        };
        if o != output_id || !h.visible {
            continue;
        }
        let ids = c.header_ids.entry(h.window).or_default();
        let r = rect(h.rect.x, h.rect.y, h.rect.w, h.rect.h);
        let (fill, ink, set) = if h.active && focused == Some(h.window) {
            (c.colors.focused, c.colors.text_on_focused, &ids.focused)
        } else if h.active {
            (c.colors.unfocused, c.colors.text, &ids.unfocused)
        } else {
            (c.colors.raised, c.colors.text, &ids.inactive)
        };
        let bevel = bevel_px(scale);
        let inner = rect(
            r.loc.x + bevel,
            r.loc.y + bevel,
            r.size.w - 2 * bevel,
            r.size.h - 2 * bevel,
        );
        let title =
            c.wm.state
                .window(h.window)
                .map(|w| w.title.as_str())
                .unwrap_or("");
        if let Some(buf) = c.titles.get(
            h.window,
            &Spec {
                title,
                size: (inner.size.w, inner.size.h),
                color: ink,
                scale,
                typography: &c.typography,
                inset: c.title_inset,
            },
        ) && let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            inner.loc.to_f64(),
            &buf,
            None,
            None,
            None,
            Kind::Unspecified,
        ) {
            out.push(RotElement::Memory(e));
        }
        let (pieces, n) = border_pieces(
            r,
            3 * bevel,
            bevel,
            fill,
            c.colors.bevel_light,
            c.colors.bevel_dark,
        );

        for (i, pr, col) in pieces.iter().take(n).filter(|p| p.0 < 4) {
            if let Some(id) = set.get(*i) {
                out.push(solid(id, *pr, c.theme_commit, *col));
            }
        }
        if let Some(id) = set.get(4) {
            out.push(solid(id, inner, c.theme_commit, fill));
        }
    }
}

fn layer_elements<R: RotRenderer>(
    renderer: &mut R,
    out: &mut Vec<RotElement<R>>,
    output: &Output,
    layer: Layer,
    scale: Scale<f64>,
    protected: Option<bool>,
) {
    let map = layer_map_for_output(output);
    for l in map.layers_on(layer).rev().filter(|l| {
        protected.is_none_or(|p| crate::protocols::protected_surface(l.wl_surface()) == p)
    }) {
        let Some(geo) = map.layer_geometry(l) else {
            continue;
        };
        let loc = geo.loc.to_physical_precise_round(scale);
        out.extend(
            AsRenderElements::<R>::render_elements::<WaylandSurfaceRenderElement<R>>(
                l, renderer, loc, scale, 1.0,
            )
            .into_iter()
            .map(RotElement::Surface),
        );
    }
}

fn x11_or_elements<R: RotRenderer>(
    c: &mut Core,
    renderer: &mut R,
    out: &mut Vec<RotElement<R>>,
    og: Rectangle<i32, smithay::utils::Logical>,
    scale: Scale<f64>,
) {
    for i in (0..c.x11_or.len()).rev() {
        let Some(x) = c.x11_or.get(i) else { continue };
        let g = x.geometry();
        if !g.overlaps(og) {
            continue;
        }
        let Some(s) = x.wl_surface() else { continue };
        let loc = (g.loc - og.loc).to_physical_precise_round(scale);
        out.extend(
            render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<R>>(
                renderer,
                &s,
                loc,
                scale,
                1.0,
                Kind::Unspecified,
            )
            .into_iter()
            .map(RotElement::Surface),
        );
    }
}

fn cursor_elements<R: RotRenderer>(
    c: &mut Core,
    renderer: &mut R,
    out: &mut Vec<RotElement<R>>,
    output: &Output,
) {
    let Some(og) = c.space.output_geometry(output) else {
        return;
    };
    let pos = c.pointer_location();
    if !og.to_f64().contains(pos) {
        return;
    }
    let fscale = output.current_scale().fractional_scale();
    let scale = Scale::from(fscale);
    let rel = pos - og.loc.to_f64();
    if let CursorImageStatus::Surface(s) = &c.cursor_status
        && !s.is_alive()
    {
        c.cursor_status = CursorImageStatus::default_named();
    }
    match c.cursor_status.clone() {
        CursorImageStatus::Hidden => {}
        CursorImageStatus::Surface(s) => {
            let hot = with_states(&s, |st| {
                st.data_map
                    .get::<CursorImageSurfaceData>()
                    .map(|d| d.lock().map(|a| a.hotspot).unwrap_or_default())
                    .unwrap_or_default()
            });
            let loc = (rel - hot.to_f64()).to_physical(scale).to_i32_round();
            out.extend(
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<R>>(
                    renderer,
                    &s,
                    loc,
                    scale,
                    1.0,
                    Kind::Cursor,
                )
                .into_iter()
                .map(RotElement::Surface),
            );
        }
        CursorImageStatus::Named(icon) => {
            let (buf, hot) = c.cursors.get(icon, fscale);
            let loc = (rel - hot.to_f64()).to_physical(scale);
            if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                loc,
                &buf,
                None,
                None,
                None,
                Kind::Cursor,
            ) {
                out.push(RotElement::Memory(e));
            }
        }
    }
    if let Some(icon) = c.dnd_icon.clone()
        && icon.is_alive()
    {
        let loc = rel.to_physical(scale).to_i32_round();
        out.extend(
            render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<R>>(
                renderer,
                &icon,
                loc,
                scale,
                1.0,
                Kind::Unspecified,
            )
            .into_iter()
            .map(RotElement::Surface),
        );
    }
}

pub fn window_capture_elements<R: RotRenderer>(
    c: &Core,
    renderer: &mut R,
    id: rot_layout::WindowId,
    scale: f64,
    out: &mut Vec<RotElement<R>>,
) {
    let Some(w) = c.windows.get(&id) else {
        return;
    };
    if w.wl_surface()
        .is_none_or(|s| crate::protocols::protected_surface(&s))
    {
        return;
    }
    let scale = Scale::from(scale);
    let loc = (Point::<i32, smithay::utils::Logical>::default() - w.geometry().loc)
        .to_physical_precise_round(scale);
    out.extend(
        AsRenderElements::<R>::render_elements::<WaylandSurfaceRenderElement<R>>(
            w, renderer, loc, scale, 1.0,
        )
        .into_iter()
        .map(RotElement::Surface),
    );
}

pub fn output_elements<R: RotRenderer>(
    c: &mut Core,
    renderer: &mut R,
    output: &Output,
    cursor: bool,
    scene: Scene,
    out: &mut Vec<RotElement<R>>,
) -> Color {
    out.clear();
    let scale = Scale::from(output.current_scale().fractional_scale());
    let Some(og) = c.space.output_geometry(output) else {
        return BLANK;
    };
    let full = Rectangle::<i32, Physical>::from_size(og.size.to_physical_precise_round(scale));
    let ids = c.output_ids(output);

    if cursor {
        cursor_elements(c, renderer, out, output);
    }

    if c.lock.is_locked() {
        if let Some(s) = c.lock.surface_for(output).map(|ls| ls.wl_surface().clone()) {
            out.extend(
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<R>>(
                    renderer,
                    &s,
                    (0, 0),
                    scale,
                    1.0,
                    Kind::Unspecified,
                )
                .into_iter()
                .map(RotElement::Surface),
            );
        }
        let black = BLANK;
        out.push(solid(
            &ids.lock_blank,
            full,
            CommitCounter::default(),
            black,
        ));
        return black;
    }

    if scene == Scene::Screen {
        layer_elements(renderer, out, output, Layer::Overlay, scale, Some(true));
    }
    x11_or_elements(c, renderer, out, og, scale);
    layer_elements(renderer, out, output, Layer::Overlay, scale, Some(false));
    let Some(oid) = c.output_id(output) else {
        return c.colors.background;
    };

    let top = c.frames.iter().rev().find(|f| f.output == oid);
    let fullscreen = top.is_some_and(|f| f.fullscreen);
    if !fullscreen {
        layer_elements(
            renderer,
            out,
            output,
            Layer::Top,
            scale,
            scene.unprotected(),
        );
    }
    for i in (0..c.frames.len()).rev() {
        let Some(&f) = c.frames.get(i) else { continue };
        if f.output == oid {
            window_elements(c, renderer, out, &f, scale, scene);
        }
    }
    header_elements(c, renderer, out, oid, scale.x);
    if fullscreen {
        layer_elements(
            renderer,
            out,
            output,
            Layer::Top,
            scale,
            scene.unprotected(),
        );
    }
    layer_elements(
        renderer,
        out,
        output,
        Layer::Bottom,
        scale,
        scene.unprotected(),
    );
    layer_elements(
        renderer,
        out,
        output,
        Layer::Background,
        scale,
        scene.unprotected(),
    );
    if let Some(buf) = c
        .wallpaper
        .buffer(&output.name(), (full.size.w as u32, full.size.h as u32))
        && let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            (0.0, 0.0),
            &buf,
            None,
            None,
            Some(og.size),
            Kind::Unspecified,
        )
    {
        out.push(RotElement::Memory(e));
    }
    let ground = c.wallpaper.solid();
    out.push(solid(&ids.background, full, c.theme_commit, ground));
    ground
}

fn zoomed<R: RotRenderer>(
    e: RotElement<R>,
    origin: Point<i32, Physical>,
    zoom: f64,
) -> RotElement<R> {
    match e {
        RotElement::Surface(e) if e.kind() != Kind::Cursor => {
            RotElement::SurfaceZoom(RescaleRenderElement::from_element(e, origin, zoom))
        }
        RotElement::Solid(e) if e.kind() != Kind::Cursor => {
            RotElement::SolidZoom(RescaleRenderElement::from_element(e, origin, zoom))
        }
        RotElement::Memory(e) if e.kind() != Kind::Cursor => {
            RotElement::MemoryZoom(RescaleRenderElement::from_element(e, origin, zoom))
        }
        other => other,
    }
}

pub fn magnify<R: RotRenderer>(c: &Core, output: &Output, out: &mut Vec<RotElement<R>>) {
    if c.zoom <= 1.0 || c.lock.is_locked() {
        return;
    }
    let Some(og) = c.space.output_geometry(output) else {
        return;
    };
    let scale = Scale::from(output.current_scale().fractional_scale());
    let pos = c.pointer_location();
    let rel = if og.to_f64().contains(pos) {
        pos - og.loc.to_f64()
    } else {
        Point::from((f64::from(og.size.w) / 2.0, f64::from(og.size.h) / 2.0))
    };
    let origin: Point<i32, Physical> = rel.to_physical(scale).to_i32_round();
    *out = std::mem::take(out)
        .into_iter()
        .map(|e| zoomed(e, origin, c.zoom))
        .collect();
}
