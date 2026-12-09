//! The widgets of this slice. Each file keeps behaviour (state + `input`),
//! metrics (`measure`) and appearance (`paint`, reading only its `Look`)
//! apart.
//!
//! Component families of the "Component library scope" that are not built
//! yet plug in here as new widget modules (and, for popups, as additional
//! surfaces in `crate::wayland`):
//!
//! ROT-GAP(ui-menus): menu bar, menus/submenus with accelerators, context
//! menus, command palette, menu/split buttons — need xdg_popup surfaces
//! (see `wayland.rs`) and a shortcut registry.
//! ROT-GAP(ui-toolbars): toolbar (configurable), status bar, toggle/icon
//! buttons — need icon loading (SVG/PNG via tiny-skia) first.
//! ROT-GAP(ui-containers): tabs, stack/pages, split pane, docking, group
//! box, expander — layout exists (flex/grid/scroll); the interactive
//! containers do not.
//! ROT-GAP(ui-dialogs): modal/modeless dialogs, confirmation dialogs,
//! popovers and tooltips — need transient toplevels/xdg_popup.
//! ROT-GAP(ui-inputs): search field, spin box, slider, range, radio,
//! switch, combo/dropdown with search, date/time, colour, font and file
//! pickers (portal), key-binding capture.
//! ROT-GAP(ui-data-views): virtualized tree and table (sortable, resizable,
//! editable columns), icon grid, breadcrumbs — `List`'s row virtualization
//! is the pattern to extend.
//! ROT-GAP(ui-feedback): progress (determinate/indeterminate), level
//! meters, sparklines/charts, notifications, inline banners, empty/error
//! states.
//! ROT-GAP(ui-rich-text): multi-line editor (undo/redo, find/replace), rich
//! text view, code editor, image view, custom canvas — `TextEdit` and
//! rot-text's wrapping/line motions are the base.

mod button;
mod checkbox;
mod label;
mod list;
mod separator;
mod text_input;

pub use button::Button;
pub use checkbox::Checkbox;
pub use label::Label;
pub use list::{List, ListRow};
pub use separator::Separator;
pub use text_input::TextInput;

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
    if cx.focused && cx.window_focused {
        let fw = cx.line(cx.theme.metrics.border);
        cx.painter.frame(inner, fw, look.focus);
        return inner.inset(fw);
    }
    inner
}
