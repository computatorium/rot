//! The widgets of this slice. Each file keeps behaviour (state + `input`),
//! metrics (`measure`) and appearance (`paint`, reading only its `Look`)
//! apart.
//!
//! Component families of the "Component library scope" that are not built
//! yet plug in here as new widget modules:
//!
//! ROT-GAP(ui-menus): searchable command palette, menu/split buttons — the
//! menu model and `MenuPanel` popups they would reuse exist.
//! ROT-GAP(ui-toolbars): toolbar (configurable), status bar, toggle/icon
//! buttons — need icon loading (SVG/PNG via tiny-skia) first.
//! ROT-GAP(ui-containers): tabs, stack/pages, split pane, docking, group
//! box, expander — layout exists (flex/grid/scroll); the interactive
//! containers do not.
//! ROT-GAP(ui-inputs): search field, range (two-thumb slider), date/time,
//! colour, font and file pickers (portal), key-binding capture.
//! ROT-GAP(ui-data-views): breadcrumbs, column drag-reordering
//! (the virtualized `Table` and `Tree` are built).
//! ROT-GAP(ui-feedback): progress (determinate/indeterminate), level
//! meters, sparklines/charts, notifications, inline banners, empty/error
//! states.
//! ROT-GAP(ui-rich-text): multi-line editor (undo/redo, find/replace), rich
//! text view, code editor, image view, custom canvas — `TextEdit` and
//! rot-text's wrapping/line motions are the base.

mod button;
mod checkbox;
mod combo;
mod icon;
mod icon_grid;
mod label;
mod list;
mod menu;
mod radio;
mod scrollbar;
mod separator;
mod slider;
mod spinbox;
mod stack;
mod switch;
mod table;
#[cfg(test)]
mod table_tests;
mod text_input;
mod tooltip;
mod tree;

pub use button::Button;
pub use checkbox::Checkbox;
pub use combo::{ComboBox, SEARCH_THRESHOLD, filter_items};
pub use icon::Icon;
pub(crate) use icon::paint_icon;
pub use icon_grid::IconGrid;
pub use label::Label;
pub use list::{List, ListRow};
pub use menu::{
    ContextMenu, ItemKind, Menu, MenuBar, MenuItem, MenuNav, MenuPanel, NavKey, NavOut,
    split_mnemonic,
};
pub use radio::RadioGroup;
pub use scrollbar::ScrollBar;
pub use separator::Separator;
pub use slider::{Slider, frac_at, snap_to_step, thumb_pos};
pub use spinbox::{SpinBox, SpinModel};
pub use stack::{SidebarStack, Tabs};
pub use switch::Switch;
pub use table::{
    Cell, Column, Expand, Selection, SortDir, Table, TableModel, elided_layout, max_row_offset,
    next_sort, offset_for_row, resize_width, visible_rows,
};
pub use text_input::TextInput;
pub use tooltip::TooltipPanel;
pub(crate) use tooltip::tooltip_popup;
pub use tree::{Tree, TreeCells, TreeData, TreeNode};

use rot_text::TextLayout;

use crate::geom::PxRect;

/// Physical top-left for a text layout of `h` logical px, vertically
/// centred in `px`, starting `pad_px` physical px from the left edge.
pub(crate) fn text_origin(px: PxRect, pad_px: i32, l: &TextLayout, scale: f32) -> (f32, f32) {
    let th = l.height() * scale;
    let y = px.y0 as f32 + ((px.h() as f32 - th) / 2.0).round();
    ((px.x0 + pad_px) as f32, y)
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
