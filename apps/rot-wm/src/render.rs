//! Render elements for one output, front to back.
//!
//! Unlocked: cursor, drag icon, overlay layers, then either (fullscreen
//! window shown) windows above the top layer, or the top layer above
//! windows; then bottom and background layers and the solid `background`
//! token. Each window is its surface tree and popups followed by its
//! border. Locked: cursor, the output's lock surface, solid black —
//! never anything from the session.
//!
//! Every element keeps a stable id across frames (windows by surface,
//! borders by window and piece, the background by output), so the damage
//! tracker redraws only what changed.

use std::collections::HashMap;

use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::solid::SolidColorRenderElement;
use smithay::backend::renderer::element::surface::{
    WaylandSurfaceRenderElement, render_elements_from_surface_tree,
};
use smithay::backend::renderer::element::{AsRenderElements, Id, Kind};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::utils::CommitCounter;
use smithay::desktop::{LayerSurface, layer_map_for_output};
use smithay::input::pointer::{CursorImageStatus, CursorImageSurfaceData};
use smithay::output::Output;
use smithay::reexports::wayland_server::Resource;
use smithay::render_elements;
use smithay::utils::{Physical, Point, Rectangle, Scale};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::wlr_layer::Layer;

use crate::state::Core;
use crate::theme::Color;
use crate::wm::Frame;

render_elements! {
    pub RotElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Solid=SolidColorRenderElement,
    Memory=MemoryRenderBufferRenderElement<GlesRenderer>,
}

impl std::fmt::Debug for RotElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RotElement::Surface(_) => f.write_str("Surface"),
            RotElement::Solid(_) => f.write_str("Solid"),
            RotElement::Memory(_) => f.write_str("Memory"),
            RotElement::_GenericCatcher(_) => f.write_str("_"),
        }
    }
}

/// Stable ids for a window's border pieces, one set per colour state so a
/// focus change replaces (and so damages) exactly the border.
pub struct BorderIds {
    focused: [Id; 8],
    unfocused: [Id; 8],
    urgent: [Id; 8],
}

impl Default for BorderIds {
    fn default() -> Self {
        BorderIds {
            focused: std::array::from_fn(|_| Id::new()),
            unfocused: std::array::from_fn(|_| Id::new()),
            urgent: std::array::from_fn(|_| Id::new()),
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

fn solid(id: &Id, r: Rectangle<i32, Physical>, commit: CommitCounter, color: Color) -> RotElement {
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

/// The pieces of a border of width `b` around `r` (outer rectangle):
/// a 1px raised bevel (light top/left, dark bottom/right) outside a
/// `b - 1` ring of the state colour. A 1px border is just the ring.
pub fn border_pieces(
    r: Rectangle<i32, Physical>,
    b: i32,
    ring: Color,
    light: Color,
    dark: Color,
) -> Vec<(usize, Rectangle<i32, Physical>, Color)> {
    let (x, y, w, h) = (r.loc.x, r.loc.y, r.size.w, r.size.h);
    let mut v = Vec::with_capacity(8);
    let (rx, ry, rw, rh, rb) = if b >= 2 {
        v.push((0, rect(x, y, w - 1, 1), light));
        v.push((1, rect(x, y + 1, 1, h - 2), light));
        v.push((2, rect(x, y + h - 1, w, 1), dark));
        v.push((3, rect(x + w - 1, y, 1, h - 1), dark));
        (x + 1, y + 1, w - 2, h - 2, b - 1)
    } else {
        (x, y, w, h, b)
    };
    v.push((4, rect(rx, ry, rw, rb), ring));
    v.push((5, rect(rx, ry + rh - rb, rw, rb), ring));
    v.push((6, rect(rx, ry + rb, rb, rh - 2 * rb), ring));
    v.push((7, rect(rx + rw - rb, ry + rb, rb, rh - 2 * rb), ring));
    v.into_iter()
        .filter(|(_, r, _)| r.size.w > 0 && r.size.h > 0)
        .collect()
}

fn surface_has_buffer(
    s: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
) -> bool {
    smithay::backend::renderer::utils::with_renderer_surface_state(s, |st| st.buffer().is_some())
        .unwrap_or(false)
}

fn window_elements(
    c: &Core,
    renderer: &mut GlesRenderer,
    f: &Frame,
    scale: Scale<f64>,
    border_ids: &HashMap<rot_layout::WindowId, BorderIds>,
    out: &mut Vec<RotElement>,
) {
    let Some(w) = c.windows.get(&f.id) else {
        return;
    };
    let Some(toplevel) = w.toplevel() else { return };
    if !surface_has_buffer(toplevel.wl_surface()) {
        return;
    }
    let geo = w.geometry();
    let origin = Point::<i32, Physical>::from((f.content.x, f.content.y));
    let loc = origin - geo.loc.to_physical_precise_round(scale);
    out.extend(
        AsRenderElements::<GlesRenderer>::render_elements::<
            WaylandSurfaceRenderElement<GlesRenderer>,
        >(w, renderer, loc, scale, 1.0)
        .into_iter()
        .map(RotElement::Surface),
    );
    if f.border > 0
        && let Some(ids) = border_ids.get(&f.id)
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
        for (i, r, col) in border_pieces(outer, b, ring, c.colors.bevel_light, c.colors.bevel_dark)
        {
            out.push(solid(&set[i], r, c.theme_commit, col));
        }
    }
}

fn layer_elements(
    renderer: &mut GlesRenderer,
    output: &Output,
    layer: Layer,
    scale: Scale<f64>,
    out: &mut Vec<RotElement>,
) {
    let map = layer_map_for_output(output);
    let layers: Vec<LayerSurface> = map.layers_on(layer).rev().cloned().collect();
    for l in layers {
        let Some(geo) = map.layer_geometry(&l) else {
            continue;
        };
        let loc = geo.loc.to_physical_precise_round(scale);
        out.extend(
            AsRenderElements::<GlesRenderer>::render_elements::<
                WaylandSurfaceRenderElement<GlesRenderer>,
            >(&l, renderer, loc, scale, 1.0)
            .into_iter()
            .map(RotElement::Surface),
        );
    }
}

/// Cursor (and drag icon) elements at the pointer, if it is on `output`.
fn cursor_elements(
    c: &mut Core,
    renderer: &mut GlesRenderer,
    output: &Output,
    out: &mut Vec<RotElement>,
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
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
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
    if let Some(icon) = &c.dnd_icon
        && icon.is_alive()
    {
        let loc = rel.to_physical(scale).to_i32_round();
        out.extend(
            render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                renderer,
                icon,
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

/// All elements of `output`, front to back, plus the clear colour.
pub fn output_elements(
    c: &mut Core,
    renderer: &mut GlesRenderer,
    output: &Output,
) -> (Vec<RotElement>, Color) {
    let mut out = Vec::new();
    let scale = Scale::from(output.current_scale().fractional_scale());
    let Some(og) = c.space.output_geometry(output) else {
        return (out, [0.0, 0.0, 0.0, 1.0]);
    };
    let full = Rectangle::<i32, Physical>::from_size(og.size.to_physical_precise_round(scale));
    let ids = c.output_ids(output);

    cursor_elements(c, renderer, output, &mut out);

    if c.lock.is_locked() {
        if let Some(ls) = c.lock.surface_for(output) {
            out.extend(
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                    renderer,
                    ls.wl_surface(),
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
        return (out, black);
    }

    layer_elements(renderer, output, Layer::Overlay, scale, &mut out);
    let oid = c.output_id(output);
    let frames: Vec<Frame> = c
        .frames
        .iter()
        .rev()
        .filter(|f| Some(f.output) == oid)
        .copied()
        .collect();
    let fullscreen = frames.first().is_some_and(|f| f.fullscreen);
    let border_ids = std::mem::take(&mut c.border_ids);
    if fullscreen {
        for f in &frames {
            window_elements(c, renderer, f, scale, &border_ids, &mut out);
        }
        layer_elements(renderer, output, Layer::Top, scale, &mut out);
    } else {
        layer_elements(renderer, output, Layer::Top, scale, &mut out);
        for f in &frames {
            window_elements(c, renderer, f, scale, &border_ids, &mut out);
        }
    }
    c.border_ids = border_ids;
    layer_elements(renderer, output, Layer::Bottom, scale, &mut out);
    layer_elements(renderer, output, Layer::Background, scale, &mut out);
    out.push(solid(
        &ids.background,
        full,
        c.theme_commit,
        c.colors.background,
    ));
    (out, c.colors.background)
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
            let p = border_pieces(r, b, RING, L, D);
            // Ring area = outer - inner, no overlaps (pairwise disjoint).
            assert_eq!(area(&p), 100 * 50 - (100 - 2 * b) * (50 - 2 * b), "b={b}");
            for (i, a) in p.iter().enumerate() {
                for c in &p[i + 1..] {
                    assert!(!a.1.overlaps(c.1), "b={b}: {a:?} overlaps {c:?}");
                }
                assert!(r.contains_rect(a.1));
            }
            let bevel = p.iter().filter(|x| x.2 != RING).count();
            assert_eq!(bevel, if b >= 2 { 4 } else { 0 });
        }
    }
}
