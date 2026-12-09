//! Rot's native toolkit.
//!
//! Layers, each usable on its own:
//!
//! - [`geom`], [`layout`]: logical edges, pixel snapping, flex and grid —
//!   pure functions;
//! - [`TextEdit`]: the editing model shared by text widgets;
//! - [`theme`]: `rot_theme::Tokens` → per-family [`Look`]s and density
//!   [`Metrics`]; loader for `rot.toml [appearance]`;
//! - [`Painter`]: exact rectangles, bevels, text and tiny-skia paths on a
//!   premultiplied RGBA/BGRA target;
//! - [`Widget`] + [`Ui`]: retained tree with typed ids, layout pass,
//!   per-widget damage, focus chain and input routing — no Wayland, fully
//!   testable;
//! - [`run`] (module `wayland`): the platform layer — xdg-toplevel or
//!   layer-shell surface, wl_shm double buffering, frame callbacks,
//!   fractional scale, keyboard/pointer, clipboard, IME, accessibility —
//!   on one calloop loop.
//!
//! ```no_run
//! use rot_ui::{App, Button, Event, Layout, Space, Ui, WindowSpec};
//!
//! struct Hello { ok: rot_ui::Id<Button> }
//! impl App for Hello {
//!     fn event(&mut self, ui: &mut Ui, e: Event) {
//!         match e {
//!             Event::Clicked(w) if w == self.ok => ui.quit(),
//!             Event::Cancel | Event::CloseRequested => ui.quit(),
//!             _ => {}
//!         }
//!     }
//! }
//!
//! let mut ui = Ui::new(&rot_ui::theme::load_tokens_or_builtin());
//! let root = ui.root();
//! ui.set_layout(root, Layout::column().pad(Space::Md));
//! let ok = ui.add(root, Button::new("OK"), Layout::default());
//! rot_ui::run(WindowSpec::toplevel("Hello", "org.rot.Hello", 320, 120), ui, Hello { ok }).unwrap();
//! ```

#[cfg(feature = "accessibility")]
mod a11y;
mod edit;
pub mod geom;
pub mod layout;
mod paint;
pub mod theme;
mod ui;
mod wayland;
mod widget;
mod widgets;

pub use edit::{Step, TextEdit};
pub use geom::{Bounds, PxRect};
pub use layout::{Align, Arrange, Direction, Justify, Layout, Size, Space};
pub use paint::{Painter, read_pixel};
pub use rot_text::{PixelOrder, TextSystem};
pub use rot_theme::{Rgba, Tokens};
/// Layer-shell layers.
pub use smithay_client_toolkit::shell::wlr_layer::Layer;
pub use theme::{Edge, FontRole, Look, LookOverride, Metrics, Theme};
pub use ui::{AccessNode, Ui};
pub use wayland::{
    Anchor, App, Extent, KeyboardMode, LayerSpec, SurfaceKind, WindowSpec, check_display, run,
};
pub use widget::{
    Access, BUTTON_LEFT, BUTTON_MIDDLE, BUTTON_RIGHT, Container, CursorShape, Cx, Event, Id,
    ImeState, Input, Key, KeyPress, Mods, PaintCx, Request, Role, Widget, WidgetId,
};
pub use widgets::{Button, Checkbox, Label, List, ListRow, Separator, TextInput};

#[cfg(test)]
mod tests;
