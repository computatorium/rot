//! Rot's native toolkit.
//!
//! Layers, each usable on its own:
//!
//! - [`geom`], [`layout`]: logical edges, pixel snapping, flex and grid on taffy —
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
mod anim;
mod clipboard;
mod dialog;
mod edit;
pub mod env;
pub mod geom;
mod image;
pub mod layout;
mod paint;
mod popup;
mod report;
mod scrollbar;
mod shortcut;
pub mod standard;
mod surfaces;
mod textarea;
pub mod theme;
mod ui;
mod video;
mod waker;
pub mod watch;
mod wayland;
mod widget;
mod widgets;

pub use anim::Tween;
pub use clipboard::{ClipData, TEXT_MIMES, pick_mime};
pub use dialog::{
    BodyBuilder, ButtonRole, DialogBody, DialogButton, DialogId, DialogOut, DialogResult,
    DialogSpec, DialogState, DialogWidth, MESSAGE_CANCEL, MESSAGE_CONFIRM, MessageDialog, Value,
};
pub use edit::{EditKind, History, Step, TextEdit, wipe};
pub use env::Env;
pub use geom::{Bounds, PxRect};
pub use image::{Image, ImageStore, icon, set_icon_resolver};
pub use layout::{Align, Arrange, Direction, Justify, Layout, MAX_TRACKS, Size, Space, Track};
pub use paint::{Painter, read_pixel, render_path};
pub use popup::{
    Adjust, IRect, KeyAction, Placement, PopupContent, PopupResult, PopupSpec, Positioner, Side,
    WidgetPopup,
};
pub use ropey;
pub use rot_core::uri::uri_list_paths;
pub use rot_text::{PixelOrder, TextSystem};
pub use rot_theme::TextRole;
pub use rot_theme::{Rgba, Tokens};
pub use scrollbar::{Part as ScrollPart, Thumb as ScrollThumb};
pub use shortcut::{Chord, Scope, ShortcutError, Shortcuts};
/// Layer-shell layers.
pub use smithay_client_toolkit::shell::wlr_layer::Layer;
pub use standard::{
    KeyDef, KeyMap, MenuSpec, STANDARD_KEYS, bind_keys, load_config, standard_menu_bar,
};
pub use surfaces::{OutputEvent, OutputId, OutputInfo, SurfaceId};
pub use textarea::{Highlighter, Mark, TextArea, TextAreaOptions};
pub use theme::SynRole;
pub use theme::{Edge, Look, LookOverride, Metrics, Theme, Tone};
pub use ui::{AccessDelta, AccessNode, FrameTime, TimerId, Ui};
pub use video::{NativeSurface, VideoSurface};
pub use waker::{JobFailed, Message, Waker};
pub use wayland::{
    Anchor, App, Extent, Host, KeyboardMode, LayerSpec, MultiApp, State as WlState, SurfaceKind,
    WindowSpec, Wire, check_display, run, run_multi,
};
pub use widget::{
    Access, Avail, BUTTON_LEFT, BUTTON_MIDDLE, BUTTON_RIGHT, CellAccess, Change, Chrome,
    Constraint, Container, CursorShape, Cx, EditCmd, Event, HeaderAccess, Id, ImeState, Input, Key,
    KeyPress, MeasureCx, Measured, Mods, PaintCx, Point, Request, Role, RowAccess, SurfaceRequest,
    TableAccess, Widget, WidgetId,
};
pub use widgets::{
    Breadcrumbs, Button, ButtonStyle, Cell, Checkbox, Column, ColumnWidth, ComboBox, ContextMenu,
    Expand, Icon, IconGrid, ItemKind, Label, LevelMeter, LineChart, List, ListRow, Menu, MenuBar,
    MenuItem, MenuNav, MenuPanel, NavKey, NavOut, PointerArea, PointerEvent, Progress,
    ProgressState, RadioGroup, SEARCH_THRESHOLD, ScrollBar, SearchField, Selection, Separator,
    SidebarStack, Slider, SortDir, Sparkline, SpinBox, SpinModel, SplitPane, StatusBar, Switch,
    Table, TableModel, Tabs, TextInput, ToolItem, Toolbar, TooltipPanel, Tree, TreeCells, TreeData,
    TreeNode, fill_px, filter_items, frac_at, max_row_offset, next_sort, offset_for_row,
    resize_width, snap_to_step, split_mnemonic, thumb_pos, visible_rows,
};
// Dates and colours.
pub use widgets::{
    Clock, ColorButton, ColorModel, ColorPart, ColorPicker, DateEdit, DateGrid, DayItem,
    GridGeometry, MonthView, PickerGeometry, Segment, TimeEdit, TimeModel, WEEKS, alpha_pixels,
    fraction_at, hue_pixels, plane_pixels,
};

// Gap checkpoint B: canvas, image view, find bar, file dialog.
pub use dialog::{DialogLogic, Finish, LogicOut, PATHS_KEY};
pub use file_dialog::{FILE_CANCEL, FILE_OK, FileDialog, Filter, glob_match};
pub use widgets::{Canvas, CanvasDelegate, FindBar, FindOpts, Fit, ImageView, Matcher};

mod file_dialog;

#[cfg(test)]
mod container_tests;
#[cfg(test)]
mod core_tests;
#[cfg(test)]
mod date_color_tests;
#[cfg(test)]
mod env_tests;
#[cfg(test)]
mod frame_tests;
#[cfg(test)]
mod gap_tests;
#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod pipeline_tests;
#[cfg(test)]
mod pointer_tests;
#[cfg(test)]
mod table_ui_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod widget_tests;
