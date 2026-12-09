//! The widgets. Each file keeps behaviour (state + `input`),
//! metrics (`measure`) and appearance (`paint`, reading only its `Look`)
//! apart.
//!
//! Component families that do not exist yet plug in here as new widget
//! modules:
//!
//! ROT-GAP(ui-menus): searchable command palette, menu/split buttons — the
//! menu model and `MenuPanel` popups they would reuse exist.
//! ROT-GAP(ui-toolbars): stand-alone toggle and icon buttons; keyboard
//! navigation inside a `Toolbar` (it is pointer-only; its commands have
//! shortcuts). `Toolbar` and `StatusBar` are built.
//! ROT-GAP(ui-containers): docking, group box, expander (`Tabs`,
//! `SidebarStack` page stacks and `SplitPane` are built).
//! ROT-GAP(ui-inputs): range (two-thumb slider), font picker, key-binding
//! capture (`SearchField`, `FindBar`, `DateEdit`, `TimeEdit` and
//! `ColorPicker` are built).
//! ROT-GAP(ui-data-views): column drag-reordering (`Table`, `Tree`,
//! `IconGrid` and `Breadcrumbs` are built, with in-place cell editing).
//! ROT-GAP(ui-feedback): notifications, inline banners, empty/error states
//! (`Progress`, `LevelMeter`, `Sparkline`, `LineChart` are built).
//! ROT-GAP(ui-rich-text): multi-line editor (undo/redo), rich text view,
//! code editor (`Canvas`, `ImageView` and `FindBar` are built) — `TextEdit`
//! and rot-text's wrapping/line motions are the base.

mod breadcrumbs;
mod button;
mod canvas;
mod chart;
mod checkbox;
mod combo;
mod faces;
mod find;
mod icon;
mod icon_grid;
mod image_view;
mod label;
mod list;
mod menu;
mod meter;
mod pointer_area;
mod progress;
mod radio;
mod scrollbar;
mod search;
mod separator;
mod slider;
mod spinbox;
mod split;
mod stack;
mod status;
mod switch;
mod table;
#[cfg(test)]
mod table_tests;
mod tabs;
mod text_input;
mod toolbar;
mod tooltip;
mod tree;

// Dates and colours.
mod color_picker;
mod date_edit;
mod date_grid;

pub use breadcrumbs::Breadcrumbs;
pub use button::{Button, ButtonStyle};
pub use canvas::{Canvas, CanvasDelegate};
pub use chart::{LineChart, Sparkline};
pub use checkbox::Checkbox;
pub use combo::{ComboBox, SEARCH_THRESHOLD, filter_items};
pub use find::{FindBar, FindOpts, Matcher};
pub use icon::Icon;
pub(crate) use icon::paint_icon;
pub use icon_grid::IconGrid;
pub use image_view::{Fit, ImageView};
pub use label::Label;
pub use list::{List, ListRow};
pub use menu::{
    ContextMenu, ItemKind, Menu, MenuBar, MenuItem, MenuNav, MenuPanel, NavKey, NavOut,
    split_mnemonic,
};
pub use meter::LevelMeter;
pub use pointer_area::{PointerArea, PointerEvent};
pub use progress::Progress;
pub use radio::RadioGroup;
pub use scrollbar::ScrollBar;
pub use search::SearchField;
pub use separator::Separator;
pub use slider::{Slider, frac_at, snap_to_step, thumb_pos};
pub use spinbox::{SpinBox, SpinModel};
pub use split::SplitPane;
pub use stack::SidebarStack;
pub use status::{ProgressState, StatusBar};
pub use switch::Switch;
pub use table::{
    Cell, Column, ColumnWidth, Expand, Selection, SortDir, Table, TableModel, max_row_offset,
    next_sort, offset_for_row, resize_width, visible_rows,
};
pub use tabs::Tabs;
pub use text_input::TextInput;
pub use toolbar::{ToolItem, Toolbar};
pub use tooltip::TooltipPanel;
pub(crate) use tooltip::tooltip_popup;
pub use tree::{Tree, TreeCells, TreeData, TreeNode};

// Dates and colours.
pub use color_picker::{
    ColorButton, ColorModel, ColorPicker, Part as ColorPart, PickerGeometry, alpha_pixels,
    fraction_at, hue_pixels, plane_pixels,
};
pub use date_edit::{Clock, DateEdit, Segment, TimeEdit, TimeModel};
pub use date_grid::{DateGrid, DayItem, GridGeometry, MonthView, WEEKS};

use rot_text::TextLayout;

use crate::geom::PxRect;

/// Baseline (from the top, logical px) of a text `l` centred vertically in
/// a box `h` tall: what a control reports for `Align::Baseline`. Unrounded:
/// rounding happens once, in [`baseline_origin`].
pub(crate) fn centred_baseline(h: f32, l: &TextLayout) -> f32 {
    (h - l.height()) / 2.0 + l.first_baseline()
}

/// The physical pixel row of a logical baseline `y`. Every text that sits
/// on a shared baseline snaps through here, so two widgets whose
/// baselines agree (within a thousandth of a px, the layout's own
/// tolerance) land on the same row at every scale.
pub(crate) fn snap_baseline(y: f32, scale: f32) -> i32 {
    crate::geom::px(
        crate::geom::px(f64::from(y) * 1000.0, 1.0) as f32 / 1000.0,
        scale,
    )
}

/// Physical top-left for text `l` centred vertically in `bounds`, starting
/// `pad_px` from the left of `px` (its snapped box): the vertical origin
/// places the first baseline on the row [`snap_baseline`] picks for the
/// box's baseline. The one text placement rule: every widget that draws a
/// line of text, with or without a reported baseline, goes through here.
pub(crate) fn text_origin(
    bounds: crate::geom::Bounds,
    px: PxRect,
    pad_px: i32,
    l: &TextLayout,
    scale: f32,
) -> (f32, f32) {
    let row = snap_baseline(bounds.y0 + centred_baseline(bounds.h(), l), scale);
    (
        (px.x0 + pad_px) as f32,
        row as f32 - l.first_baseline() * scale,
    )
}

/// The logical box of a physical sub-rectangle (a row or a cell a widget
/// laid out in whole pixels), for [`text_origin`].
pub(crate) fn within(px: PxRect, scale: f32) -> crate::geom::Bounds {
    let s = if scale.is_finite() && scale > 0.0 {
        f64::from(scale)
    } else {
        1.0
    };
    let at = |v: i32| (f64::from(v) / s) as f32;
    crate::geom::Bounds::new(at(px.x0), at(px.y0), at(px.x1), at(px.y1))
}

/// The physical pixel at a physical `origin` plus a logical offset `off`
/// (a caret or underline inside text drawn at `origin`).
pub(crate) fn at_px(origin: f32, off: f32, scale: f32) -> i32 {
    crate::geom::px(f64::from(origin) + f64::from(off) * f64::from(scale), 1.0)
}

/// The physical box of a layout-relative rectangle `r` (logical) of text
/// drawn at the physical origin `(tx, ty)`: each edge snaps by itself.
pub(crate) fn rect_at(tx: f32, ty: f32, r: &rot_text::Rect, scale: f32) -> PxRect {
    PxRect::new(
        at_px(tx, r.x, scale),
        at_px(ty, r.y, scale),
        at_px(tx, r.x + r.w, scale),
        at_px(ty, r.y + r.h, scale),
    )
}

/// [`centred_baseline`] for the text of `look` in a control `h` tall, for
/// controls that do not keep a layout of their own at measure time.
pub(crate) fn control_baseline(cx: &mut crate::MeasureCx<'_>, look: &crate::Look, h: f32) -> f32 {
    let l = cx
        .text
        .layout_cached("Ag", cx.theme.text_style(look), None, cx.scale);
    centred_baseline(h, &l)
}

/// Bevel/border width and focus ring drawn the same way by every control.
pub(crate) fn control_frame(
    cx: &mut crate::PaintCx<'_, '_>,
    look: &crate::Look,
    px: PxRect,
    pressed: bool,
) -> PxRect {
    let ring = cx.focused && cx.window_focused;
    control_frame_ring(cx, look, px, pressed, ring)
}

/// [`control_frame`] with the focus ring decided by the caller (one ring
/// for a widget that draws several boxes).
pub(crate) fn control_frame_ring(
    cx: &mut crate::PaintCx<'_, '_>,
    look: &crate::Look,
    px: PxRect,
    pressed: bool,
    ring: bool,
) -> PxRect {
    use crate::theme::Edge;
    let bw = cx.line(cx.theme.metrics.bevel);
    let inner = match look.edge {
        Edge::Flat => px,
        Edge::Border => {
            cx.painter.frame(px, bw, look.border);
            px.inset(bw)
        }
        Edge::Raised => {
            cx.painter
                .bevel(px, bw, !pressed, look.bevel_light, look.bevel_dark);
            px.inset(bw)
        }
        Edge::Sunken => {
            cx.painter
                .bevel(px, bw, false, look.bevel_light, look.bevel_dark);
            px.inset(bw)
        }
    };
    if ring {
        let fw = cx.line(cx.theme.metrics.border);
        cx.painter.frame(inner, fw, look.focus);
        return inner.inset(fw);
    }
    inner
}

/// How many of `inner` pixels a fraction fills: whole pixels, clamped.
pub fn fill_px(frac: f32, inner: i32) -> i32 {
    let f = if frac.is_finite() { frac } else { 0.0 };
    (crate::geom::px(f.clamp(0.0, 1.0) * inner as f32, 1.0)).clamp(0, inner.max(0))
}

/// A fraction made safe: non-finite becomes 0, the rest is clamped to 0..1.
pub(crate) fn clamp01(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Trough of meters, progress bars and charts: `bg` and the look's edge
/// (a 1 px border by default). Returns the inside.
pub(crate) fn trough(cx: &mut crate::PaintCx<'_, '_>, look: &crate::Look, px: PxRect) -> PxRect {
    if let Some(bg) = look.bg {
        cx.painter.fill(px, bg);
    }
    control_frame_ring(cx, look, px, false, false)
}

/// A bar of `w` px from the left of `inner` in `fill`, with `text` centred
/// over the whole inside: `fg` over the trough, `on_fill` over the bar
/// (inversion). Shared by progress bars and level meters.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bar_with_text(
    cx: &mut crate::PaintCx<'_, '_>,
    inner: PxRect,
    bar: PxRect,
    fill: rot_theme::Rgba,
    text: Option<&TextLayout>,
    fg: rot_theme::Rgba,
    on_fill: rot_theme::Rgba,
) {
    cx.painter.fill(bar.intersect(&inner), fill);
    let Some(l) = text else { return };
    let tw = crate::geom::px(l.width(), cx.scale);
    let (x, y) = text_origin(
        within(inner, cx.scale),
        inner,
        ((inner.w() - tw) / 2).max(0),
        l,
        cx.scale,
    );
    let clip = cx.painter.clip();
    cx.painter.set_clip(clip.intersect(&inner));
    cx.painter.text(cx.text, l, x, y, fg);
    let on = clip.intersect(&bar).intersect(&inner);
    if !on.is_empty() {
        cx.painter.set_clip(on);
        cx.painter.text(cx.text, l, x, y, on_fill);
    }
    cx.painter.set_clip(clip);
}

/// The check mark in a `w x h` box.
pub(crate) fn check_mark(w: f32, h: f32) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(w * 0.2, h * 0.52);
    pb.line_to(w * 0.42, h * 0.74);
    pb.line_to(w * 0.8, h * 0.28);
    pb.finish()
}

/// A small vector shape (check mark, arrow, cross, chart line) rasterized
/// once per box size and stroke width as a coverage mask and blitted in
/// any colour, so repainting it allocates nothing.
#[derive(Default)]
pub(crate) struct Glyph {
    key: Option<(i32, i32, u32)>,
    mask: Option<crate::Image>,
}

impl Glyph {
    /// Forget the mask (the shape's data changed).
    pub(crate) fn clear(&mut self) {
        self.key = None;
        self.mask = None;
    }

    /// Draw the shape in `colour` into `area` (physical px). `shape` builds
    /// the path in `w x h` box coordinates and runs only when `area`'s size
    /// or `stroke` differ from the cached mask. `stroke` `None` fills.
    pub(crate) fn draw(
        &mut self,
        painter: &mut crate::Painter<'_>,
        area: PxRect,
        colour: rot_theme::Rgba,
        stroke: Option<f32>,
        shape: impl FnOnce(f32, f32) -> Option<tiny_skia::Path>,
    ) {
        if area.is_empty() {
            return;
        }
        let key = (area.w(), area.h(), stroke.map_or(0, f32::to_bits));
        if self.key != Some(key) {
            self.key = Some(key);
            let black = rot_theme::Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            };
            self.mask = shape(area.w() as f32, area.h() as f32).and_then(|path| {
                crate::render_path(area.w() as u32, area.h() as u32, &path, black, stroke)
            });
        }
        if let Some(mask) = &self.mask {
            painter.image(mask, area, Some(colour));
        }
    }
}
