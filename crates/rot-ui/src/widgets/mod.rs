mod annotate;
mod ansi;
mod breadcrumbs;
mod button;
mod canvas;
mod card;
mod chart;
mod checkbox;
mod combo;
mod empty;
mod faces;
mod find;
mod font_picker;
mod format_bar;
mod icon;
mod icon_grid;
mod image_view;
mod key_capture;
mod label;
mod list;
mod menu;
mod meter;
mod pointer_area;
mod progress;
mod radio;
mod ring;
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
mod tabs;
mod tags;
mod text_input;
mod toolbar;
mod tooltip;
mod tree;

mod color_picker;
mod date_edit;
mod date_grid;

pub use annotate::Style as MarkStyle;
pub use ansi::Ansi;
pub use breadcrumbs::Breadcrumbs;
pub use button::{Button, ButtonStyle};
pub use canvas::{Canvas, CanvasDelegate};
pub use card::{Card, CardContent};
pub use chart::{LineChart, Sparkline};
pub use checkbox::Checkbox;
pub use combo::{ComboBox, SEARCH_THRESHOLD, filter_items};
pub use empty::Empty;
pub use find::{FindBar, FindOpts, Matcher};
pub use font_picker::FontPicker;
pub use format_bar::{FormatBar, FormatCommand};
pub use icon::Icon;
pub(crate) use icon::paint_icon;
pub use icon_grid::IconGrid;
pub use image_view::{
    ACTIVATE_DOUBLE, ACTIVATE_MARKS, ACTIVATE_NEXT, ACTIVATE_PREVIOUS, ACTIVATE_TEXT, Backdrop,
    ImageView, Wheel,
};
pub use key_capture::{Capture, KeyCapture};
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
pub use ring::Ring;
pub use scrollbar::ScrollBar;
pub use search::SearchField;
pub use separator::Separator;
pub use slider::{Slider, frac_at, snap_to_step, thumb_pos};
pub use spinbox::{SpinBox, SpinModel};
pub use split::{Pane, SplitPane};
pub use stack::SidebarStack;
pub use status::{ProgressState, StatusBar, StatusReport};
pub use switch::Switch;
pub use table::{
    Cell, Column, ColumnWidth, Expand, Selection, SortDir, Table, TableModel, max_row_offset,
    next_sort, offset_for_row, resize_width, visible_rows,
};
pub use tabs::Tabs;
pub use tags::TagInput;
pub use text_input::TextInput;
pub use toolbar::{ToolItem, ToolStrip, Toolbar};
pub use tooltip::TooltipPanel;
pub(crate) use tooltip::tooltip_popup;
pub use tree::{Tree, TreeCells, TreeData, TreeNode};

pub use color_picker::{
    ColorButton, ColorModel, ColorPicker, Part as ColorPart, PickerGeometry, alpha_pixels,
    fraction_at, hue_pixels, plane_pixels,
};
pub use date_edit::{Clock, DateEdit, Segment, TimeEdit, TimeModel};
pub use date_grid::{DateGrid, DayItem, GridGeometry, MonthView, WEEKS};

use rot_text::TextLayout;

use crate::geom::PxRect;

pub(crate) fn centred_baseline(h: f32, l: &TextLayout) -> f32 {
    (h - l.height()) / 2.0 + l.first_baseline()
}

pub(crate) fn text_origin(px: PxRect, pad_px: i32, l: &TextLayout) -> (f32, f32) {
    ((px.x0 + pad_px) as f32, l.centred_top(px.y0, px.h()))
}

pub(crate) fn within(px: PxRect, scale: f32) -> crate::geom::Bounds {
    let s = if scale.is_finite() && scale > 0.0 {
        f64::from(scale)
    } else {
        1.0
    };
    let at = |v: i32| (f64::from(v) / s) as f32;
    crate::geom::Bounds::new(at(px.x0), at(px.y0), at(px.x1), at(px.y1))
}

pub(crate) fn at_px(origin: f32, off: f32, scale: f32) -> i32 {
    crate::geom::px(f64::from(origin) + f64::from(off) * f64::from(scale), 1.0)
}

pub(crate) fn paint_marks(
    cx: &mut crate::widget::PaintCx<'_, '_>,
    layout: &TextLayout,
    origin: (f32, f32),
    marks: &[std::ops::Range<usize>],
    look: &crate::theme::Look,
) {
    if marks.is_empty() {
        return;
    }
    let clip = cx.painter.clip();
    for m in marks {
        layout.selection_rects_with(m.clone(), |r| {
            let rp = rect_at(origin.0, origin.1, &r, cx.scale).intersect(&clip);
            if rp.is_empty() {
                return;
            }
            cx.painter.set_clip(rp);
            cx.painter.fill(rp, look.selection);
            cx.painter
                .text(cx.text, layout, origin.0, origin.1, look.selection_text);
        });
    }
    cx.painter.set_clip(clip);
}

pub(crate) fn rect_at(tx: f32, ty: f32, r: &rot_text::Rect, scale: f32) -> PxRect {
    PxRect::new(
        at_px(tx, r.x, scale),
        at_px(ty, r.y, scale),
        at_px(tx, r.x + r.w, scale),
        at_px(ty, r.y + r.h, scale),
    )
}

pub(crate) fn control_baseline(cx: &mut crate::MeasureCx<'_>, look: &crate::Look, h: f32) -> f32 {
    let l = cx
        .text
        .layout_cached("Ag", cx.theme.text_style(look), None, cx.scale);
    centred_baseline(h, &l)
}

pub(crate) fn control_frame(
    cx: &mut crate::PaintCx<'_, '_>,
    look: &crate::Look,
    px: PxRect,
    pressed: bool,
) -> PxRect {
    let ring = cx.focused && cx.window_focused;
    control_frame_ring(cx, look, px, pressed, ring)
}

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

pub(crate) fn focus_label(
    cx: &mut crate::PaintCx<'_, '_>,
    look: &crate::Look,
    row: PxRect,
    x: f32,
    l: &TextLayout,
) -> bool {
    if !(cx.focused && cx.window_focused) || l.width() <= 0.0 {
        return false;
    }
    let gap = crate::geom::px(look.pad_x / 2.0, cx.scale).max(1);
    let x0 = crate::geom::px(x, 1.0) - gap;
    let x1 = (crate::geom::px(x + l.width(), 1.0) + gap).min(row.x1);
    let fw = cx.line(cx.theme.metrics.border);
    cx.painter
        .frame(PxRect::new(x0, row.y0, x1, row.y1), fw, look.focus);
    true
}

pub fn fill_px(frac: f32, inner: i32) -> i32 {
    let f = if frac.is_finite() { frac } else { 0.0 };
    (crate::geom::px(f.clamp(0.0, 1.0) * inner as f32, 1.0)).clamp(0, inner.max(0))
}

pub(crate) fn clamp01(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub(crate) fn trough(cx: &mut crate::PaintCx<'_, '_>, look: &crate::Look, px: PxRect) -> PxRect {
    if let Some(bg) = look.bg {
        cx.painter.fill(px, bg);
    }
    control_frame_ring(cx, look, px, false, false)
}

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
    let (x, y) = text_origin(inner, ((inner.w() - tw) / 2).max(0), l);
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

const TICK_WEIGHT: f32 = 1.6;

pub(crate) fn tick_stroke(cx: &crate::PaintCx<'_, '_>) -> f32 {
    cx.line(cx.theme.metrics.border) as f32 * TICK_WEIGHT
}

pub(crate) fn check_mark(w: f32, h: f32) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(w * 0.2, h * 0.52);
    pb.line_to(w * 0.42, h * 0.74);
    pb.line_to(w * 0.8, h * 0.28);
    pb.finish()
}

#[derive(Default)]
pub(crate) struct Glyph {
    key: Option<(i32, i32, u32)>,
    mask: Option<crate::Image>,
}

impl Glyph {
    pub(crate) fn clear(&mut self) {
        self.key = None;
        self.mask = None;
    }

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
