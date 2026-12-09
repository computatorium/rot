//! Render elements for one output, front to back.
//!
//! Unlocked: cursor, drag icon, X11 override-redirect windows (menus,
//! tooltips), overlay layers, then either (fullscreen window shown)
//! windows above the top layer, or the top layer above windows; then
//! bottom and background layers and the solid `background` token. Each
//! window is its surface tree and popups followed by its border; tab/stack
//! headers of tree layouts are drawn as compact bars. Locked: cursor, the
//! output's lock surface, solid black — never anything from the session.
//!
//! Every element keeps a stable id across frames (windows by surface,
//! borders and headers by window, piece and colour state, the background
//! by output), so the damage tracker redraws only what changed. Elements
//! go into `Core::elements`, a Vec reused across frames.

use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::solid::SolidColorRenderElement;
use smithay::backend::renderer::element::surface::{
    WaylandSurfaceRenderElement, render_elements_from_surface_tree,
};
use smithay::backend::renderer::element::{AsRenderElements, Id, Kind};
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
use crate::theme::Color;
use crate::titles::Spec;
use crate::wm::Frame;

render_elements! {
    pub RotElement<R> where R: ImportAll + ImportMem;
    Surface=WaylandSurfaceRenderElement<R>,
    Solid=SolidColorRenderElement,
    Memory=MemoryRenderBufferRenderElement<R>,
}

/// What the render helpers need from a renderer (GLES on the primary GPU,
/// the multi-GPU renderer for outputs of other GPUs).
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
            RotElement::_GenericCatcher(_) => f.write_str("_"),
        }
    }
}

/// Stable ids for a window's border (or header) pieces, one set per
/// colour state so a state change replaces (and so damages) exactly them.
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

/// Ids that live as long as an output.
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

/// Border pieces: (piece index, rectangle, colour); `n` of 8 are used.
pub type Pieces = ([(usize, Rectangle<i32, Physical>, Color); 8], usize);

/// The pieces of a border of width `b` around `r` (outer rectangle).
/// From 3 px on: a 1 px raised bevel (light top/left, dark bottom/right)
/// outside a `b - 1` ring of the state colour. Up to 2 px the whole width
/// is the state colour, so focus stays obvious on thin borders.
pub fn border_pieces(
    r: Rectangle<i32, Physical>,
    b: i32,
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
    let (rx, ry, rw, rh, rb) = if b >= 3 {
        push((0, rect(x, y, w - 1, 1), light));
        push((1, rect(x, y + 1, 1, h - 2), light));
        push((2, rect(x, y + h - 1, w, 1), dark));
        push((3, rect(x + w - 1, y, 1, h - 1), dark));
        (x + 1, y + 1, w - 2, h - 2, b - 1)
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

fn window_elements<R: RotRenderer>(
    c: &mut Core,
    renderer: &mut R,
    out: &mut Vec<RotElement<R>>,
    f: &Frame,
    scale: Scale<f64>,
) {
    let Some(w) = c.windows.get(&f.id) else {
        return;
    };
    let Some(surface) = w.wl_surface() else {
        return; // X11 window not yet associated
    };
    if !surface_has_buffer(&surface) {
        return;
    }
    let geo = w.geometry();
    let origin = Point::<i32, Physical>::from((f.content.x, f.content.y));
    let loc = origin - geo.loc.to_physical_precise_round(scale);
    out.extend(
        AsRenderElements::<R>::render_elements::<WaylandSurfaceRenderElement<R>>(
            w, renderer, loc, scale, 1.0,
        )
        .into_iter()
        .map(RotElement::Surface),
    );
    if f.border > 0
        && let Some(ids) = c.border_ids.get(&f.id)
    {
        // Hug the client's actual size (it may lag a resize), but never
        // exceed the cell.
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
        let (pieces, n) = border_pieces(outer, b, ring, c.colors.bevel_light, c.colors.bevel_dark);
        for (i, r, col) in pieces.iter().take(n) {
            if let Some(id) = set.get(*i) {
                out.push(solid(id, *r, c.theme_commit, *col));
            }
        }
    }
}

/// Tab/stack headers of tree layouts on `output`: a flat bar per entry
/// with the window's title, accent for the focused window's tab,
/// `unfocused` for the other active tab, `raised` with a 1 px bevel for
/// inactive ones.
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
        let inner = rect(r.loc.x + 1, r.loc.y + 1, r.size.w - 2, r.size.h - 2);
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
        let (pieces, n) = border_pieces(r, 3, fill, c.colors.bevel_light, c.colors.bevel_dark);
        // Pieces 0..4 are the bevel; the fill is the fifth id of the set.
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
) {
    let map = layer_map_for_output(output);
    for l in map.layers_on(layer).rev() {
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

/// X11 override-redirect windows (menus, tooltips) on this output, topmost
/// first.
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

/// Cursor (and drag icon) elements at the pointer, if it is on `output`.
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

/// A window alone (surface tree and popups) at the origin, for window
/// captures.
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

/// Fill `c.elements` with everything on `output`, front to back, and
/// return the clear colour. `cursor` = include the pointer (screencopy may
/// leave it out).
pub fn output_elements<R: RotRenderer>(
    c: &mut Core,
    renderer: &mut R,
    output: &Output,
    cursor: bool,
    out: &mut Vec<RotElement<R>>,
) -> Color {
    out.clear();
    let scale = Scale::from(output.current_scale().fractional_scale());
    let Some(og) = c.space.output_geometry(output) else {
        return [0.0, 0.0, 0.0, 1.0];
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
        let black = [0.0, 0.0, 0.0, 1.0];
        out.push(solid(
            &ids.lock_blank,
            full,
            CommitCounter::default(),
            black,
        ));
        return black;
    }

    x11_or_elements(c, renderer, out, og, scale);
    layer_elements(renderer, out, output, Layer::Overlay, scale);
    let Some(oid) = c.output_id(output) else {
        return c.colors.background;
    };
    // Frames are bottom-most first; draw from the top.
    let top = c.frames.iter().rev().find(|f| f.output == oid);
    let fullscreen = top.is_some_and(|f| f.fullscreen);
    if !fullscreen {
        layer_elements(renderer, out, output, Layer::Top, scale);
    }
    for i in (0..c.frames.len()).rev() {
        let Some(&f) = c.frames.get(i) else { continue };
        if f.output == oid {
            window_elements(c, renderer, out, &f, scale);
        }
    }
    header_elements(c, renderer, out, oid, scale.x);
    if fullscreen {
        layer_elements(renderer, out, output, Layer::Top, scale);
    }
    layer_elements(renderer, out, output, Layer::Bottom, scale);
    layer_elements(renderer, out, output, Layer::Background, scale);
    out.push(solid(
        &ids.background,
        full,
        c.theme_commit,
        c.colors.background,
    ));
    c.colors.background
}

#[cfg(test)]
mod tests {
    use super::*;

    const RING: Color = [1.0, 0.0, 0.0, 1.0];
    const L: Color = [1.0, 1.0, 1.0, 1.0];
    const D: Color = [0.0, 0.0, 0.0, 1.0];

    fn area(v: &[(usize, Rectangle<i32, Physical>, Color)]) -> i32 {
        v.iter().map(|(_, r, _)| r.size.w * r.size.h).sum()
    }

    #[test]
    fn border_pieces_tile_the_ring_exactly() {
        for b in 1..6 {
            let r = rect(10, 20, 100, 50);
            let (p, n) = border_pieces(r, b, RING, L, D);
            let p = &p[..n];
            // Ring area = outer - inner, no overlaps (pairwise disjoint).
            assert_eq!(area(p), 100 * 50 - (100 - 2 * b) * (50 - 2 * b), "b={b}");
            for (i, a) in p.iter().enumerate() {
                for c in &p[i + 1..] {
                    assert!(!a.1.overlaps(c.1), "b={b}: {a:?} overlaps {c:?}");
                }
                assert!(r.contains_rect(a.1));
            }
            let bevel = p.iter().filter(|x| x.2 != RING).count();
            assert_eq!(bevel, if b >= 3 { 4 } else { 0 });
        }
    }

    #[test]
    fn thin_borders_are_entirely_the_state_colour() {
        // The default 2 px border must show the accent across its full
        // width (the first VM test found a 1 px ring indistinct).
        let (p, n) = border_pieces(rect(0, 0, 40, 30), 2, RING, L, D);
        assert!(p[..n].iter().all(|x| x.2 == RING));
        assert_eq!(area(&p[..n]), 40 * 30 - 36 * 26);
    }
}
