//! The widgets of this slice. Each file keeps behaviour (state + `input`),
//! metrics (`measure`) and appearance (`paint`, reading only its `Look`)
//! apart.
//!
//! Component families of the "Component library scope" that are not built
//! yet plug in here as new widget modules:
//!
//! ROT-GAP(ui-menus): searchable command palette, menu/split buttons — the
//! menu model and `MenuPanel` popups they would reuse exist.
//! ROT-GAP(ui-toolbars): stand-alone toggle and icon buttons; keyboard
//! navigation inside a `Toolbar` (it is pointer-only; its commands have
//! shortcuts). `Toolbar` and `StatusBar` are built.
//! ROT-GAP(ui-containers): docking, group box, expander (`Tabs`,
//! `SidebarStack` page stacks and `SplitPane` are built).
//! ROT-GAP(ui-inputs): range (two-thumb slider), date/time, colour and font
//! pickers, key-binding capture (`SearchField` and `FindBar` are built).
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
mod find;
mod icon;
mod icon_grid;
mod image_view;
mod label;
mod list;
mod menu;
mod meter;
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

// Dates and colours (checkpoint D).
mod color_picker;
mod date_edit;
mod date_grid;

pub use breadcrumbs::Breadcrumbs;
pub use button::Button;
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
pub use progress::{PROGRESS_CYCLE, Progress};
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
    Cell, Column, Expand, Selection, SortDir, Table, TableModel, elided_layout, max_row_offset,
    next_sort, offset_for_row, resize_width, visible_rows,
};
pub use tabs::Tabs;
pub use text_input::TextInput;
pub use toolbar::{ToolItem, Toolbar};
pub use tooltip::TooltipPanel;
pub(crate) use tooltip::tooltip_popup;
pub use tree::{Tree, TreeCells, TreeData, TreeNode};

// Dates and colours (checkpoint D).
pub use color_picker::{
    ColorButton, ColorModel, ColorPicker, Part as ColorPart, PickerGeometry, alpha_pixels,
    fraction_at, hue_pixels, plane_pixels,
};
pub use date_edit::{Clock, DateEdit, Segment, TimeEdit, TimeModel};
pub use date_grid::{DateGrid, DayItem, GridGeometry, MonthView, WEEKS};

use rot_text::TextLayout;

use crate::geom::PxRect;

/// Physical top-left for a text layout of `h` logical px, vertically
/// centred in `px`, starting `pad_px` physical px from the left edge.
pub(crate) fn text_origin(px: PxRect, pad_px: i32, l: &TextLayout, scale: f32) -> (f32, f32) {
    let th = l.height() * scale;
    let y = px.y0 as f32 + ((px.h() as f32 - th) / 2.0).round();
    ((px.x0 + pad_px) as f32, y)
}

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
    crate::geom::px((f64::from(y) * 1000.0).round() / 1000.0, scale)
}

/// Physical top-left for text `l` centred vertically in `bounds`, starting
/// `pad_px` from the left of `px` (its snapped box): the vertical origin
/// places the first baseline on the row [`snap_baseline`] picks for the
/// box's baseline, the one rule for every widget that reports a baseline.
pub(crate) fn baseline_origin(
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
    ((f.clamp(0.0, 1.0) * inner as f32).round() as i32).clamp(0, inner.max(0))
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
    let tw = (l.width() * cx.scale).round() as i32;
    let (x, y) = text_origin(inner, ((inner.w() - tw) / 2).max(0), l, cx.scale);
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

/// The layout cached in `slot` if it is for `text` at scale `s`, else a
/// fresh one from `make` (kept for the next call).
pub(crate) fn keyed_layout<'c>(
    slot: &'c mut Option<(String, f32, TextLayout)>,
    text: &str,
    s: f32,
    make: impl FnOnce() -> TextLayout,
) -> &'c TextLayout {
    let fresh = match slot.take() {
        Some(c) if c.0 == text && c.1 == s => c,
        _ => (text.to_string(), s, make()),
    };
    &slot.insert(fresh).2
}

/// A cached single-line text layout, rebuilt when the text or scale
/// changes (theme changes call `invalidate`, which clears it).
#[derive(Default)]
pub(crate) struct TextCache(Option<(String, TextLayout)>);

impl TextCache {
    pub(crate) fn get(
        &mut self,
        ts: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        look: &crate::Look,
        text: &str,
        scale: f32,
    ) -> &TextLayout {
        let fresh = match self.0.take() {
            Some(c) if c.0 == text && c.1.scale() == scale => c,
            _ => (
                text.to_string(),
                ts.layout(text, theme.text_style(look), None, scale),
            ),
        };
        &self.0.insert(fresh).1
    }
    pub(crate) fn clear(&mut self) {
        self.0 = None;
    }
}
