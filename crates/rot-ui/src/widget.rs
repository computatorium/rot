//! The widget contract.
//!
//! A widget is a plain struct implementing [`Widget`]: it owns its state
//! (behaviour), reports an intrinsic size (metrics), handles [`Input`]
//! (behaviour), paints itself from its family's [`Look`] (appearance) and
//! describes itself for assistive technology. The tree, layout, focus,
//! damage and routing live in [`crate::Ui`], so a widget never positions
//! its siblings or touches Wayland. Restyling = a different `Look`
//! (theme, app style or per-instance [`crate::LookOverride`]); behaviour
//! code never reads colours.

use std::any::Any;
use std::collections::VecDeque;

use rot_base::stats::{self, Stat};
use rot_text::{Rect, TextSystem};

use crate::dialog::{DialogId, DialogResult, DialogSpec};
use crate::env::Env;
use crate::geom::{Bounds, PxRect};
use crate::image::{IconKey, Image, Lookup};
use crate::paint::Painter;
use crate::popup::{PopupResult, PopupSpec};
use crate::shortcut::Shortcuts;
use crate::theme::{Look, LookOverride, Theme};

/// Stable identifier of a node in a [`crate::Ui`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WidgetId {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

impl WidgetId {
    /// A number unique among live widgets (for accessibility ids).
    pub fn raw(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.index)
    }
}

/// A [`WidgetId`] that remembers the widget type, for typed access with
/// [`crate::Ui::get`] / [`crate::Ui::get_mut`].
pub struct Id<W> {
    pub(crate) id: WidgetId,
    _w: std::marker::PhantomData<fn() -> W>,
}

impl<W> Id<W> {
    pub(crate) fn new(id: WidgetId) -> Id<W> {
        Id {
            id,
            _w: std::marker::PhantomData,
        }
    }
    pub fn id(&self) -> WidgetId {
        self.id
    }
}

impl<W> Clone for Id<W> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<W> Copy for Id<W> {}
impl<W> PartialEq for Id<W> {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
    }
}
impl<W> Eq for Id<W> {}
impl<W> std::fmt::Debug for Id<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Id({:?})", self.id)
    }
}
impl<W> PartialEq<Id<W>> for WidgetId {
    fn eq(&self, o: &Id<W>) -> bool {
        *self == o.id
    }
}
impl<W> From<Id<W>> for WidgetId {
    fn from(i: Id<W>) -> WidgetId {
        i.id
    }
}

/// Modifier keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

/// Keys the toolkit gives meaning to; everything else is `Char`/`Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Space,
    /// The context-menu key.
    Menu,
    /// Function key F1..F24.
    F(u8),
    /// A key producing this character (lower-case for letters), for
    /// shortcuts such as Ctrl+C.
    Char(char),
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub key: Key,
    pub mods: Mods,
    /// Text the key produces with the current layout, if any.
    pub text: Option<String>,
    /// A compositor key repeat rather than a fresh press.
    pub repeat: bool,
}

impl KeyPress {
    pub fn new(key: Key) -> KeyPress {
        KeyPress {
            key,
            mods: Mods::default(),
            text: None,
            repeat: false,
        }
    }
    pub fn with_mods(mut self, m: Mods) -> KeyPress {
        self.mods = m;
        self
    }
    pub fn text(t: &str) -> KeyPress {
        let key = t.chars().next().map_or(Key::Other, Key::Char);
        KeyPress {
            key,
            mods: Mods::default(),
            text: Some(t.to_string()),
            repeat: false,
        }
    }
}

/// Pointer buttons (Linux input codes).
pub const BUTTON_LEFT: u32 = 0x110;
pub const BUTTON_RIGHT: u32 = 0x111;
pub const BUTTON_MIDDLE: u32 = 0x112;

/// Input routed to one widget. Pointer coordinates are logical and
/// relative to the window (compare with `cx.bounds`).
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    PointerEnter,
    PointerLeave,
    PointerMove {
        x: f32,
        y: f32,
    },
    /// `count` is 2 for a double click, 3 for a triple click.
    Press {
        button: u32,
        x: f32,
        y: f32,
        count: u8,
    },
    /// `inside`: released over the widget that got the press.
    Release {
        button: u32,
        x: f32,
        y: f32,
        inside: bool,
    },
    /// Scroll in logical px; `steps120` are wheel detents × 120 (0 for
    /// continuous sources such as touchpads).
    Scroll {
        dx: f32,
        dy: f32,
        steps120_x: i32,
        steps120_y: i32,
    },
    Key(KeyPress),
    FocusIn,
    FocusOut,
    /// Text arriving from a clipboard read requested by this widget.
    Paste(String),
    /// Data of the type chosen for a [`Request::PasteAs`].
    PasteData {
        mime: String,
        data: Vec<u8>,
    },
    /// IME composition (text-input-v3). Empty text ends it. The cursor is a
    /// byte range inside the preedit text.
    Preedit {
        text: String,
        cursor: Option<(usize, usize)>,
    },
    /// IME commit: insert as typed text.
    Commit(String),
    /// IME: delete bytes around the caret.
    DeleteSurrounding {
        before: usize,
        after: usize,
    },
    /// A popup this widget opened ended (see [`crate::PopupSpec`]).
    Popup(PopupResult),
}

/// A logical point in window coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub fn new(x: f32, y: f32) -> Point {
        Point { x, y }
    }
}

/// What a widget tells the application. Widget events are
/// `(WidgetId, payload)`; table and tree events carry row keys
/// ([`crate::TableModel::key`]), never row indices.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Clicked(WidgetId),
    /// A [`crate::PointerArea`] with this tag saw the pointer.
    Pointer(WidgetId, u64, crate::PointerEvent),
    Toggled(WidgetId, bool),
    /// Text or value changed by the user.
    Changed(WidgetId),
    /// Enter in a text field.
    Submitted(WidgetId),
    /// The widget lost keyboard focus (fields that apply on focus-out).
    FocusLost(WidgetId),
    /// List, combo box, radio group: the selected index changed.
    SelectionChanged(WidgetId, usize),
    /// List row activated (Enter, double click, or click when configured).
    Activated(WidgetId, usize),
    /// A paste was refused (for example more than 64 MiB): say so, do not
    /// insert anything.
    PasteFailed(WidgetId, String),
    /// Clipboard data asked for with [`crate::Ui::paste_as`] (or a widget's
    /// paste it did not take): the chosen MIME type and the bytes.
    Pasted(WidgetId, String, Vec<u8>),
    /// Escape not consumed by a widget.
    Cancel,
    /// A key press no widget or the focus chain consumed.
    Key(KeyPress),
    /// The window or layer surface was closed by the compositor or user.
    CloseRequested,
    /// A menu item or shortcut triggered this command id.
    Command(String),
    /// A dialog closed: the button that ended it and the values of its
    /// fields (see [`crate::DialogResult`]). Tagged dialogs: take the tag
    /// with [`crate::Ui::take_dialog_tag`].
    DialogClosed(DialogId, DialogResult),
    /// An event of a widget inside an app-built dialog body.
    Dialog(DialogId, Box<Event>),
    /// Table: the cursor row changed (its key; `None` when empty); the
    /// selected set is `Table::selection`.
    RowSelected(WidgetId, Option<u64>),
    /// Table: Enter or double click (single click when configured) on the
    /// row with this key.
    RowActivated(WidgetId, u64),
    /// Table: the user asked to sort by this column (model index) in this
    /// direction; the app supplies the sorted data.
    SortRequested(WidgetId, usize, crate::widgets::SortDir),
    /// Table: context menu wanted (right click or the Menu key) for the
    /// row with this key (`None` on empty space), at this window position.
    RowContext(WidgetId, Option<u64>, Point),
    /// Table: context menu wanted on the column header (column visibility).
    HeaderContext(WidgetId, Point),
    /// Table: column widths or visibility changed by the user.
    ColumnsChanged(WidgetId),
    /// Table: an inline edit (rename) of the cell `(key, column)` was
    /// committed with this text.
    CellEdited(WidgetId, u64, usize, String),
    /// Tree: the node with this key was expanded but its children are not
    /// loaded; the app supplies them (`TreeData::set_children`).
    TreeExpandRequested(WidgetId, u64),
    /// The compositor says the window is (not) visible to the user
    /// (xdg-toplevel `suspended`: minimized, on another workspace,
    /// occluded). Applications stop background work while it is false.
    Visible(bool),
    /// The compositor changed the window's state (xdg-toplevel configure);
    /// sent when fullscreen or maximized differs from the last report.
    WindowState {
        fullscreen: bool,
        maximized: bool,
    },
    /// Something was dropped on a widget that accepts the type
    /// ([`crate::Ui::accept_drops`]); the data is the first accepted type
    /// the source offered (see [`crate::uri_list_paths`]).
    Dropped(WidgetId, crate::ClipData),
    /// Tabs: the user asked to close tab `index` (its × button or a middle
    /// click). The app asks about unsaved work, then removes the title
    /// (`Tabs::remove`) and the page (`Ui::remove`).
    TabCloseRequested(WidgetId, usize),
    /// A [`crate::VideoSurface`] has its native surface (once per widget);
    /// `SurfaceResized` follows at once.
    SurfaceReady(WidgetId, crate::video::NativeSurface),
    /// A [`crate::VideoSurface`] changed size or scale: the buffer to
    /// render in physical pixels, and the window scale.
    SurfaceResized(WidgetId, (u32, u32), f32),
}

/// Something only the platform layer can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Offer this on the clipboard (`ClipData::text` or a `String` for text).
    SetClipboard(crate::ClipData),
    /// Offer this as the primary selection.
    SetPrimary(crate::ClipData),
    /// Read the clipboard (or primary selection) and deliver
    /// [`Input::Paste`] to `target`.
    Paste { target: WidgetId, primary: bool },
    /// Read the best of `mimes` (most wanted first) the clipboard (or
    /// primary selection) offers and deliver [`Input::PasteData`] to
    /// `target`; nothing arrives if none is offered.
    PasteAs {
        target: WidgetId,
        primary: bool,
        mimes: Vec<String>,
    },
}

/// Something only the platform layer can do with surfaces. Kept apart
/// from [`Request`] because popups carry their content.
pub enum SurfaceRequest {
    /// Open a popup child of the requesting surface; the outcome goes back
    /// to `owner` as [`Input::Popup`]. Opening replaces popups already
    /// open from the same surface.
    OpenPopup { owner: WidgetId, spec: PopupSpec },
    /// Close popups opened from the requesting surface (submenus).
    CloseChildren,
    /// Close the tooltip popup of the requesting surface.
    CloseTooltip,
    /// The widget that owned popups was removed: close those popups (and
    /// what they opened) without delivering a result.
    ClosePopupsOf(WidgetId),
    /// From inside a popup: it is done; close it (and what it opened) and
    /// tell its owner.
    PopupResult(PopupResult),
    /// Open a dialog window.
    OpenDialog { id: DialogId, spec: Box<DialogSpec> },
    /// The app closed a dialog it opened; no [`Event::DialogClosed`].
    CloseDialog(DialogId),
    /// Run this on the open dialog's own `Ui` (change its widgets); ignored
    /// if the dialog is gone.
    UpdateDialog {
        id: DialogId,
        update: Box<dyn FnOnce(&mut crate::Ui)>,
    },
    /// Top-level surfaces: change the window title.
    SetTitle(String),
    /// Top-level surfaces: enter or leave fullscreen.
    SetFullscreen(bool),
    /// Top-level surfaces: keep the screen from blanking or locking
    /// (idle inhibit) while true.
    InhibitIdle(bool),
    /// Put the native surface of a video widget at `place` (creating it
    /// first); answered with [`Event::SurfaceReady`] / `SurfaceResized`.
    PlaceVideo {
        id: WidgetId,
        place: crate::video::VideoPlace,
    },
    /// The video widget was removed: destroy its native surface.
    RemoveVideo(WidgetId),
}

/// Pointer cursor a widget wants while hovered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Default,
    Text,
    Pointer,
    /// Column edge or a vertical divider: horizontal resize.
    ResizeCol,
    /// A horizontal divider: vertical resize.
    ResizeRow,
}

/// Accessibility role, mapped to AccessKit roles by the platform layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    Group,
    Label,
    Button,
    CheckBox,
    TextInput,
    /// A multi-line text area; its value is the lines on screen.
    MultilineTextInput,
    /// A masked text field: no value is exported.
    PasswordInput,
    List,
    ListItem,
    ScrollView,
    Separator,
    RadioButton,
    Switch,
    Slider,
    SpinButton,
    ComboBox,
    Menu,
    MenuBar,
    MenuItem,
    ScrollBar,
    Tooltip,
    Dialog,
    Table,
    /// Tabs or a sidebar of pages (items = the titles).
    TabList,
    Image,
    /// Determinate or indeterminate progress (value = percent text).
    ProgressIndicator,
    /// A level in a known range (level meters).
    Meter,
    /// A picture of data (sparklines, charts); value = a text summary.
    Figure,
    /// Status bar.
    Status,
    /// Toolbar; its `items` are its buttons.
    Toolbar,
    SearchInput,
    /// Breadcrumbs; its `items` are the segment buttons.
    Navigation,
}

/// A widget's self-description for assistive technology.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Access {
    pub role: Role,
    pub label: Option<String>,
    pub value: Option<String>,
    pub toggled: Option<bool>,
    pub disabled: bool,
    /// Accessible children that are not widgets (list rows; toolbar and
    /// breadcrumb buttons): label, selected (checked for buttons), bounds
    /// (logical, window coordinates).
    pub items: Vec<(String, bool, Bounds)>,
    /// Tables and trees: counts, header and the visible rows.
    pub table: Option<Box<TableAccess>>,
}

/// A table's self-description: totals and what is on screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableAccess {
    pub rows: usize,
    pub columns: usize,
    pub header: Vec<HeaderAccess>,
    pub body: Vec<RowAccess>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HeaderAccess {
    pub column: usize,
    pub title: String,
    pub sort: Option<crate::widgets::SortDir>,
    pub bounds: Bounds,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowAccess {
    pub index: usize,
    pub selected: bool,
    /// Tree depth (1 = top level); `None` in flat tables.
    pub level: Option<usize>,
    pub expanded: Option<bool>,
    pub bounds: Bounds,
    pub cells: Vec<CellAccess>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CellAccess {
    pub column: usize,
    pub text: String,
    pub bounds: Bounds,
}

/// IME-relevant state of a focused text widget.
#[derive(Clone, Debug, PartialEq)]
pub struct ImeState {
    pub text: String,
    pub caret: usize,
    pub anchor: usize,
    /// Caret rectangle, logical window coordinates.
    pub caret_rect: Rect,
}

/// What a parent offers a leaf along one axis ([`Constraint`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Avail {
    /// The size is decided: report what the content needs at it (a label's
    /// height at a known width).
    Exact(f32),
    /// At most this much (wrap within it).
    AtMost(f32),
    /// As small as the content can get without overflowing (the widest
    /// unbreakable fragment).
    MinContent,
    /// As large as the content wants (no soft break taken).
    MaxContent,
}

impl Avail {
    /// The width to wrap within: the decided or maximum size, if any.
    pub fn limit(self) -> Option<f32> {
        match self {
            Avail::Exact(v) | Avail::AtMost(v) => Some(v),
            Avail::MinContent | Avail::MaxContent => None,
        }
    }
}

/// The question [`Widget::measure`] answers: how big is this content under
/// these constraints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Constraint {
    pub width: Avail,
    pub height: Avail,
}

impl Constraint {
    /// Unconstrained: the content's natural size.
    pub const MAX_CONTENT: Constraint = Constraint {
        width: Avail::MaxContent,
        height: Avail::MaxContent,
    };

    /// The width to wrap within, if the parent decided or limited one.
    pub fn max_w(&self) -> Option<f32> {
        self.width.limit()
    }
}

/// A leaf's answer: its content size and, for text, where the first
/// baseline sits (from the top, logical px) for [`crate::Align::Baseline`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measured {
    pub w: f32,
    pub h: f32,
    pub baseline: Option<f32>,
}

impl Measured {
    pub fn new(w: f32, h: f32) -> Measured {
        Measured {
            w,
            h,
            baseline: None,
        }
    }
    /// Report the first baseline `b` px below the top.
    pub fn with_baseline(mut self, b: f32) -> Measured {
        self.baseline = Some(b);
        self
    }
}

impl From<(f32, f32)> for Measured {
    fn from((w, h): (f32, f32)) -> Measured {
        Measured::new(w, h)
    }
}

/// What a widget change needs from the tree ([`crate::Ui::update`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing changed: no work at all.
    None,
    /// Only the pixels changed (a hover colour, a caret): repaint the box,
    /// measure and place nothing.
    Paint,
    /// The size or the children's rules may have changed: measure again
    /// along the path to the root, then place and repaint what moved.
    Layout,
}

impl From<bool> for Change {
    /// Widget setters return whether they changed anything: true is
    /// [`Change::Layout`] (the safe answer for a setter).
    fn from(changed: bool) -> Change {
        if changed {
            Change::Layout
        } else {
            Change::None
        }
    }
}

/// What a container widget keeps for its own drawing: space around its
/// children (left, top, right, bottom; logical px) and the smallest size
/// the whole node may take (a tab strip's titles).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Chrome {
    pub inset: [f32; 4],
    pub min: (f32, f32),
}

/// Context for [`Widget::measure`] and [`Widget::chrome`]. It has no event,
/// request or surface queues: measuring is pure toward the app, so the
/// engine may cache and skip it.
pub struct MeasureCx<'a> {
    pub theme: &'a Theme,
    pub text: &'a mut TextSystem,
    pub scale: f32,
    /// Right-to-left layout: rows are mirrored.
    pub rtl: bool,
    pub(crate) look: Option<&'a LookOverride>,
}

impl MeasureCx<'_> {
    /// The family look with this node's per-instance override applied.
    pub fn look(&self, family: &Look) -> Look {
        let mut l = family.clone();
        if let Some(o) = self.look {
            o.apply(&mut l);
        }
        l
    }
}

/// Context for handling input.
pub struct Cx<'a> {
    pub theme: &'a Theme,
    pub text: &'a mut TextSystem,
    pub scale: f32,
    /// The widget's laid-out box (logical, window coordinates).
    pub bounds: Bounds,
    pub id: WidgetId,
    pub focused: bool,
    pub hovered: bool,
    /// Modifiers held now (pointer gestures).
    pub mods: Mods,
    /// Right-to-left layout: rows are mirrored.
    pub rtl: bool,
    /// The window's shortcut table (menus show chords from it).
    pub shortcuts: &'a Shortcuts,
    pub(crate) look: Option<&'a LookOverride>,
    pub(crate) surfaces: &'a mut Vec<SurfaceRequest>,
    pub(crate) events: &'a mut VecDeque<Event>,
    pub(crate) requests: &'a mut Vec<Request>,
    pub(crate) repaint: bool,
    pub(crate) repaint_rects: Vec<Bounds>,
    pub(crate) relayout: bool,
    pub(crate) focus_me: bool,
    pub(crate) frame: bool,
    pub(crate) timers: &'a mut crate::ui::frame::Timers,
}

impl Cx<'_> {
    /// The family look with this node's per-instance override applied.
    pub fn look(&self, family: &Look) -> Look {
        let mut l = family.clone();
        if let Some(o) = self.look {
            o.apply(&mut l);
        }
        l
    }
    pub fn emit(&mut self, e: Event) {
        self.events.push_back(e);
    }
    pub fn request(&mut self, r: Request) {
        self.requests.push(r);
    }
    /// Repaint this widget's box.
    pub fn repaint(&mut self) {
        self.repaint = true;
    }
    /// Repaint only this part of the widget's box (logical, window
    /// coordinates): row-level damage.
    pub fn repaint_rect(&mut self, b: Bounds) {
        self.repaint_rects.push(b);
    }
    /// Size may have changed: re-run layout (implies repaint).
    pub fn relayout(&mut self) {
        self.relayout = true;
    }
    /// Ask for the next frame: [`Widget::frame`] runs when the compositor
    /// presents the previous one. A widget that is still moving asks again
    /// from `frame`; nothing is scheduled once it stops. Do not ask when
    /// `theme.tokens.motion.animates()` is false: animations jump to their
    /// end.
    pub fn request_frame(&mut self) {
        self.frame = true;
    }
    /// Deliver [`Widget::timer`] with the returned id after `after`.
    pub fn set_timer(&mut self, after: std::time::Duration) -> crate::TimerId {
        self.timers.set(self.id, after)
    }
    /// Drop a timer that has not fired (a no-op once it has).
    pub fn cancel_timer(&mut self, id: crate::TimerId) {
        self.timers.cancel(id);
    }
    /// Open a popup owned by this widget (see [`PopupSpec`]).
    pub fn open_popup(&mut self, spec: PopupSpec) {
        let owner = self.id;
        self.surfaces
            .push(SurfaceRequest::OpenPopup { owner, spec });
    }
    /// Close popups opened from this widget's surface.
    pub fn close_child_popups(&mut self) {
        self.surfaces.push(SurfaceRequest::CloseChildren);
    }
    /// Popup content widgets: finish the popup with a result.
    pub fn finish_popup(&mut self, r: PopupResult) {
        self.surfaces.push(SurfaceRequest::PopupResult(r));
    }
    /// Take keyboard focus (e.g. on click).
    pub fn request_focus(&mut self) {
        self.focus_me = true;
    }

    /// Run `f` for an embedded part of this widget (a text field inside a
    /// date editor, a spin box inside a colour picker) laid out at `bounds`
    /// and `focused`/`hovered` as the part sees them. Returns what `f`
    /// returned and the events the part emitted: they are taken out of the
    /// application's queue, so the composite decides what its own events
    /// are. Repaint, relayout and clipboard/popup requests carry over.
    pub fn part<R>(
        &mut self,
        bounds: Bounds,
        focused: bool,
        hovered: bool,
        f: impl FnOnce(&mut Cx<'_>) -> R,
    ) -> (R, Vec<Event>) {
        let before = self.events.len();
        let mut sub = Cx {
            theme: self.theme,
            text: &mut *self.text,
            scale: self.scale,
            bounds,
            id: self.id,
            focused,
            hovered,
            mods: self.mods,
            rtl: self.rtl,
            shortcuts: self.shortcuts,
            look: self.look,
            surfaces: &mut *self.surfaces,
            events: &mut *self.events,
            requests: &mut *self.requests,
            repaint: false,
            repaint_rects: Vec::new(),
            relayout: false,
            focus_me: false,
            frame: false,
            timers: &mut *self.timers,
        };
        let r = f(&mut sub);
        let (repaint, rects, relayout, focus, frame) = (
            sub.repaint,
            std::mem::take(&mut sub.repaint_rects),
            sub.relayout,
            sub.focus_me,
            sub.frame,
        );
        self.frame |= frame;
        self.repaint |= repaint;
        self.repaint_rects.extend(rects);
        self.relayout |= relayout;
        self.focus_me |= focus;
        let events = self.events.split_off(before).into();
        (r, events)
    }

    /// The editing command `k` means in a text widget: the chords of the
    /// standard commands (`copy`, `cut`, `paste`, `select_all`, `undo`,
    /// `redo`) as the app bound them from its `[keys]`, the Rot defaults
    /// for those it did not bind. The classic aliases (Shift+Insert,
    /// Ctrl+Insert, Shift+Delete) always work too.
    pub fn edit_command(&self, k: &KeyPress) -> Option<EditCmd> {
        const CMDS: [(&str, EditCmd); 6] = [
            ("copy", EditCmd::Copy),
            ("cut", EditCmd::Cut),
            ("paste", EditCmd::Paste),
            ("select_all", EditCmd::SelectAll),
            ("undo", EditCmd::Undo),
            ("redo", EditCmd::Redo),
        ];
        for (name, cmd) in CMDS {
            let hit = if self.shortcuts.is_bound(name) {
                self.shortcuts.triggers(name, k)
            } else {
                crate::standard::default_chords(name).any(|c| c.matches(k))
            };
            if hit {
                return Some(cmd);
            }
        }
        let m = k.mods;
        match k.key {
            Key::Insert if m.shift && !m.ctrl && !m.alt => Some(EditCmd::Paste),
            Key::Insert if m.ctrl && !m.shift && !m.alt => Some(EditCmd::Copy),
            Key::Delete if m.shift && !m.ctrl && !m.alt => Some(EditCmd::Cut),
            _ => None,
        }
    }
}

/// Editing commands text widgets take from the keyboard
/// ([`Cx::edit_command`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditCmd {
    Copy,
    Cut,
    Paste,
    SelectAll,
    Undo,
    Redo,
}

/// Context for painting one widget.
pub struct PaintCx<'a, 'p> {
    pub painter: &'a mut Painter<'p>,
    pub theme: &'a Theme,
    pub text: &'a mut TextSystem,
    /// The thread's shared environment (images; the theme and text system
    /// above are borrowed from it for this paint pass).
    pub(crate) env: &'a Env,
    /// The node being painted, and the widgets of this `Ui` waiting for
    /// icons ([`PaintCx::icon`]).
    pub(crate) id: WidgetId,
    pub(crate) waiting: &'a mut Vec<(WidgetId, IconKey)>,
    pub scale: f32,
    pub bounds: Bounds,
    /// `bounds` snapped to physical pixels.
    pub px: PxRect,
    pub focused: bool,
    pub hovered: bool,
    pub pressed: bool,
    /// The window has keyboard focus (focus rings only show then).
    pub window_focused: bool,
    /// Right-to-left layout: rows are mirrored.
    pub rtl: bool,
    /// Disabled ([`crate::Ui::set_disabled`]): [`PaintCx::look`] already
    /// returns muted text and no hover/pressed backgrounds.
    pub disabled: bool,
    pub(crate) look: Option<&'a LookOverride>,
}

impl PaintCx<'_, '_> {
    pub fn look(&self, family: &Look) -> Look {
        let mut l = family.clone();
        if let Some(o) = self.look {
            o.apply(&mut l);
        }
        if self.disabled {
            // Disabled text is the `unfocused` token; `muted` stays the
            // secondary-text colour.
            l.fg = self.theme.tokens.colors.unfocused;
            l.bg_hover = l.bg;
            l.bg_pressed = l.bg;
        }
        l
    }
    /// Run `f` to paint an embedded part of this widget inside `bounds`
    /// (see [`Cx::part`]); `focused` and `hovered` are the part's.
    pub fn part<R>(
        &mut self,
        bounds: Bounds,
        focused: bool,
        hovered: bool,
        f: impl FnOnce(&mut PaintCx<'_, '_>) -> R,
    ) -> R {
        let mut sub = PaintCx {
            painter: &mut *self.painter,
            theme: self.theme,
            text: &mut *self.text,
            env: self.env,
            id: self.id,
            waiting: &mut *self.waiting,
            scale: self.scale,
            bounds,
            px: crate::geom::snap(bounds, self.scale),
            focused,
            hovered,
            pressed: false,
            window_focused: self.window_focused,
            rtl: self.rtl,
            disabled: self.disabled,
            look: self.look,
        };
        f(&mut sub)
    }

    /// The colour of a semantic tone on `look` (muted when disabled).
    pub fn tone(&self, look: &Look, tone: crate::theme::Tone) -> rot_theme::Rgba {
        if self.disabled {
            return look.muted;
        }
        self.theme.tone(look, tone)
    }
    /// Logical length as whole physical pixels (≥ 1).
    pub fn line(&self, logical: f32) -> i32 {
        crate::geom::line_px(logical, self.scale)
    }

    /// The icon `name` (a theme name, a `/path`, or a fallback chain
    /// `"a;b;c"`) at `px` physical pixels, if it is loaded. Never resolves,
    /// reads or decodes anything: on a miss the request goes to the loader
    /// thread, the widget is remembered, and it is damaged (so it paints
    /// again) when the image arrives. Paint a fallback meanwhile. A hit
    /// clones an `Arc`.
    pub fn icon(&mut self, name: &str, px: u32) -> Option<Image> {
        let epoch = self.env.epoch();
        let Ok(mut images) = self.env.images.try_borrow_mut() else {
            stats::count(Stat::EnvReentry);
            return None;
        };
        let (key, found) = images.lookup(name, px, epoch);
        match found {
            Lookup::Ready(i) => Some(i),
            Lookup::Missing => None,
            Lookup::Pending => {
                if !self.waiting.contains(&(self.id, key)) {
                    self.waiting.push((self.id, key));
                }
                None
            }
        }
    }

    /// `img` at exactly `w`×`h` physical pixels, resampled once per size and
    /// cached ([`crate::image::ImageStore::scaled`]). `None` when the size
    /// is empty or too big to cache; blit the original with
    /// [`Painter::image_nearest`] then.
    pub fn scaled(&mut self, img: &Image, w: u32, h: u32) -> Option<Image> {
        match self.env.images.try_borrow_mut() {
            Ok(mut images) => images.scaled(img, w, h),
            Err(_) => {
                stats::count(Stat::EnvReentry);
                None
            }
        }
    }
}

/// One node's behaviour, metrics and appearance. All methods but `paint`
/// have defaults, so a decorative widget is a few lines.
pub trait Widget: Any {
    /// Content size (logical px) of a leaf under `c`, plus its first
    /// baseline for text. Pure toward the app ([`MeasureCx`]), so the engine
    /// caches the answer per constraint and skips the call when nothing
    /// changed. Non-wrapping controls answer the same for every constraint.
    fn measure(&mut self, _cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        Measured::default()
    }

    /// Containers with their own drawing (a tab strip, a sidebar): the space
    /// kept around the children and the minimum size. Asked when the node's
    /// style is (re)built, not per layout.
    fn chrome(&mut self, _cx: &mut MeasureCx<'_>) -> Chrome {
        Chrome::default()
    }

    /// Containers that arrange their children by their own rule (a split
    /// pane): amend the node's own layout before it becomes a style.
    fn arrange(&self, _own: &mut crate::Layout) {}

    /// The same for the layout of shown child number `index` (a split pane
    /// gives its first child the divider position).
    fn child_layout(&self, _index: usize, _child: &mut crate::Layout) {}

    /// Paint inside `cx.px`; the painter is already clipped to the damage
    /// region and the parent's clip.
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>);

    /// Handle input; return true if consumed.
    /// The next frame, after [`Cx::request_frame`]: advance animation by
    /// `t.dt`, repaint with [`Cx::repaint`], and ask again to continue.
    fn frame(&mut self, _cx: &mut Cx<'_>, _t: crate::FrameTime) {}

    /// A timer set with [`Cx::set_timer`] expired.
    fn timer(&mut self, _cx: &mut Cx<'_>, _id: crate::TimerId) {}

    /// The widget was added or changed by the app ([`crate::Ui::update`],
    /// [`crate::Ui::get_mut`]), or the theme changed: start or stop what
    /// the new state needs (frames, timers) with `cx`.
    fn changed(&mut self, _cx: &mut Cx<'_>) {}

    fn input(&mut self, _cx: &mut Cx<'_>, _ev: &Input) -> bool {
        false
    }

    /// Offered every key press before the focused widget (menu bar F10 and
    /// Alt+letter) when [`Widget::wants_global_keys`]. Return true to
    /// consume it.
    fn global_key(&mut self, _cx: &mut Cx<'_>, _k: &KeyPress) -> bool {
        false
    }

    /// Containers whose children are a stack of pages (tabs, sidebar
    /// stacks): the index of the one child laid out and shown; the others
    /// keep their state but take no space.
    fn stack_page(&self) -> Option<usize> {
        None
    }

    /// Whether child `index` takes part in layout, paint, hit and focus
    /// (a collapsed split pane hides its first child). The default shows
    /// the [`Widget::stack_page`] only.
    fn child_shown(&self, index: usize) -> bool {
        self.stack_page().is_none_or(|p| p == index)
    }

    /// F6 moves focus between the children of such containers (split
    /// panes) instead of passing the key on.
    fn cycles_panes(&self) -> bool {
        false
    }

    /// The widget is a hole over a native Wayland surface
    /// ([`crate::VideoSurface`]): the platform layer places a subsurface at
    /// its box (asked once, when added).
    fn native_surface(&self) -> bool {
        false
    }

    /// Register for [`Widget::global_key`] (asked once, when added).
    fn wants_global_keys(&self) -> bool {
        false
    }

    /// The value a form reports for this widget when it is named
    /// ([`crate::Ui::set_name`]; dialog results).
    fn form_value(&self) -> Option<crate::dialog::Value> {
        None
    }

    /// Takes part in the Tab focus chain.
    fn focusable(&self) -> bool {
        false
    }

    /// A container that takes presses of `button` before the widgets inside
    /// it see them (the outermost claimant wins).
    fn claims_press(&self, _button: u32) -> bool {
        false
    }

    /// Repaint the whole widget on press and release (pressed look).
    /// Widgets that draw no pressed state and repaint rows themselves
    /// return false.
    fn press_feedback(&self) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        CursorShape::Default
    }

    /// Scale or theme changed: drop cached text layouts and metrics.
    fn invalidate(&mut self) {}

    fn access(&self) -> Access {
        Access::default()
    }

    /// The tooltip of the part under the pointer (toolbar buttons) and
    /// that part's bounds (logical, window coordinates); used when the node
    /// has no [`crate::Ui::set_tooltip`] text.
    fn tooltip(&self) -> Option<(String, Bounds)> {
        None
    }

    /// Text widgets: state for the input method.
    fn ime(&self) -> Option<ImeState> {
        None
    }
}

/// A plain container: lays out children (by its node's [`crate::Layout`])
/// and paints an optional background.
#[derive(Clone, Debug, Default)]
pub struct Container {
    /// Paint the window background (`Theme::window`) behind children.
    pub background: bool,
}

impl Container {
    pub fn new() -> Container {
        Container::default()
    }
    pub fn with_background() -> Container {
        Container { background: true }
    }
}

impl Widget for Container {
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        // Plain containers are transparent unless the instance look gives
        // them a background or an edge.
        let mut l = cx.look(&cx.theme.window);
        if !self.background && cx.look.and_then(|o| o.bg).is_none() {
            l.bg = None;
        }
        if let Some(bg) = l.bg {
            cx.painter.fill(cx.px, bg);
        }
        let w = cx.line(cx.theme.metrics.border);
        match l.edge {
            crate::theme::Edge::Flat => {}
            crate::theme::Edge::Border => cx.painter.frame(cx.px, w, l.border),
            crate::theme::Edge::Raised | crate::theme::Edge::Sunken => cx.painter.bevel(
                cx.px,
                w,
                l.edge == crate::theme::Edge::Raised,
                l.bevel_light,
                l.bevel_dark,
            ),
        }
    }
}
