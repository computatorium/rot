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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WidgetId {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

impl WidgetId {
    pub fn raw(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.index)
    }
}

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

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

    Menu,

    F(u8),

    Char(char),
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub key: Key,
    pub mods: Mods,

    pub text: Option<String>,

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

pub const BUTTON_LEFT: u32 = 0x110;
pub const BUTTON_RIGHT: u32 = 0x111;
pub const BUTTON_MIDDLE: u32 = 0x112;

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    PointerEnter,
    PointerLeave,
    PointerMove {
        x: f32,
        y: f32,
    },

    Press {
        button: u32,
        x: f32,
        y: f32,
        count: u8,
    },

    Release {
        button: u32,
        x: f32,
        y: f32,
        inside: bool,
    },

    Scroll {
        dx: f32,
        dy: f32,
        steps120_x: i32,
        steps120_y: i32,
    },
    Key(KeyPress),
    FocusIn,
    FocusOut,

    Paste(String),

    PasteData {
        mime: String,
        data: Vec<u8>,
    },

    Preedit {
        text: String,
        cursor: Option<(usize, usize)>,
    },

    Commit(String),

    DeleteSurrounding {
        before: usize,
        after: usize,
    },

    Popup(PopupResult),
}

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

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Clicked(WidgetId),

    Pointer(WidgetId, u64, crate::PointerEvent),
    Toggled(WidgetId, bool),

    Changed(WidgetId),

    Submitted(WidgetId),

    FocusLost(WidgetId),

    SelectionChanged(WidgetId, usize),

    Activated(WidgetId, usize),

    LinkActivated(WidgetId, String),

    PasteFailed(WidgetId, String),

    Pasted(WidgetId, String, Vec<u8>),

    Cancel,

    Key(KeyPress),

    CloseRequested,

    Command(String),

    DialogClosed(DialogId, DialogResult),

    Dialog(DialogId, Box<Event>),

    RowSelected(WidgetId, Option<u64>),

    RowActivated(WidgetId, u64),

    SortRequested(WidgetId, usize, crate::widgets::SortDir),

    RowContext(WidgetId, Option<u64>, Point),

    HeaderContext(WidgetId, Point),

    ColumnsChanged(WidgetId),

    CellEdited(WidgetId, u64, usize, String),

    TreeExpandRequested(WidgetId, u64),

    Visible(bool),

    WindowActive(bool),

    WindowState { fullscreen: bool, maximized: bool },

    WidthClass(crate::theme::WidthClass),

    Dropped(WidgetId, crate::ClipData, DropInfo),

    DragOver(WidgetId, Point, DragAction),

    DragLeave(WidgetId),

    DragStarted(WidgetId, Option<u64>),

    DragEnded(WidgetId, Option<DragAction>),

    TabMoved(WidgetId, usize, usize),

    TabCloseRequested(WidgetId, usize),

    SurfaceReady(WidgetId, crate::video::NativeSurface),

    SurfaceResized(WidgetId, (u32, u32), f32),

    SurfaceLost(WidgetId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragAction {
    Copy,
    Move,
    Ask,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DragActions {
    pub copy: bool,
    pub move_: bool,
    pub ask: bool,
}

impl DragActions {
    pub const COPY: DragActions = DragActions {
        copy: true,
        move_: false,
        ask: false,
    };

    pub const ALL: DragActions = DragActions {
        copy: true,
        move_: true,
        ask: true,
    };

    pub fn allows(self, a: DragAction) -> bool {
        match a {
            DragAction::Copy => self.copy,
            DragAction::Move => self.move_,
            DragAction::Ask => self.ask,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropInfo {
    pub at: Point,
    pub action: DragAction,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DragIcon {
    pub label: String,
    pub image: Option<crate::Image>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    StartDrag {
        source: WidgetId,
        data: crate::ClipData,
        actions: DragActions,
        icon: DragIcon,
    },

    SetClipboard(crate::ClipData),

    SetPrimary(crate::ClipData),

    ClearClipboardIf(crate::ClipData),

    Paste {
        target: WidgetId,
        primary: bool,
    },

    PasteAs {
        target: WidgetId,
        primary: bool,
        mimes: Vec<String>,
    },
}

pub enum SurfaceRequest {
    OpenPopup {
        owner: WidgetId,
        spec: PopupSpec,
    },

    CloseChildren,

    CloseTooltip,

    ClosePopupsOf(WidgetId),

    PopupResult(PopupResult),

    OpenDialog {
        id: DialogId,
        spec: Box<DialogSpec>,
    },

    CloseDialog(DialogId),

    UpdateDialog {
        id: DialogId,
        update: Box<dyn FnOnce(&mut crate::Ui)>,
    },

    SetTitle(String),

    SetFullscreen(bool),

    Minimize,

    InhibitIdle(bool),

    PlaceVideo {
        id: WidgetId,
        place: crate::video::VideoPlace,
    },

    RemoveVideo(WidgetId),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Default,
    Text,
    Pointer,

    ResizeCol,

    ResizeRow,

    Crosshair,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    Group,
    Label,
    Button,
    CheckBox,
    TextInput,

    MultilineTextInput,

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

    TabList,
    Image,

    ProgressIndicator,

    Meter,

    Figure,

    Status,

    Toolbar,
    SearchInput,

    Navigation,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Access {
    pub role: Role,
    pub label: Option<String>,
    pub value: Option<String>,
    pub toggled: Option<bool>,
    pub disabled: bool,

    pub items: Vec<(String, bool, Bounds)>,

    pub table: Option<Box<TableAccess>>,
}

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

#[derive(Clone, Debug, PartialEq)]
pub struct ImeState {
    pub text: String,
    pub caret: usize,
    pub anchor: usize,

    pub caret_rect: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Avail {
    Exact(f32),

    AtMost(f32),

    MinContent,

    MaxContent,
}

impl Avail {
    pub fn limit(self) -> Option<f32> {
        match self {
            Avail::Exact(v) | Avail::AtMost(v) => Some(v),
            Avail::MinContent | Avail::MaxContent => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Constraint {
    pub width: Avail,
    pub height: Avail,
}

impl Constraint {
    pub const MAX_CONTENT: Constraint = Constraint {
        width: Avail::MaxContent,
        height: Avail::MaxContent,
    };

    pub fn max_w(&self) -> Option<f32> {
        self.width.limit()
    }
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    None,

    Paint,

    Layout,
}

impl From<bool> for Change {
    fn from(changed: bool) -> Change {
        if changed {
            Change::Layout
        } else {
            Change::None
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Chrome {
    pub inset: [f32; 4],
    pub min: (f32, f32),
}

pub struct MeasureCx<'a> {
    pub theme: &'a Theme,
    pub text: &'a mut TextSystem,
    pub scale: f32,

    pub rtl: bool,
    pub width: crate::theme::WidthClass,
    pub(crate) look: Option<&'a LookOverride>,
}

impl MeasureCx<'_> {
    pub fn look(&self, family: &Look) -> Look {
        let mut l = family.clone();
        if let Some(o) = self.look {
            o.apply(&mut l);
        }
        l
    }
}

pub struct Cx<'a> {
    pub theme: &'a Theme,
    pub text: &'a mut TextSystem,
    pub scale: f32,

    pub bounds: Bounds,
    pub id: WidgetId,
    pub focused: bool,
    pub hovered: bool,

    pub mods: Mods,

    pub rtl: bool,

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

    pub fn repaint(&mut self) {
        self.repaint = true;
    }

    pub fn repaint_rect(&mut self, b: Bounds) {
        self.repaint_rects.push(b);
    }

    pub fn relayout(&mut self) {
        self.relayout = true;
    }

    pub fn request_frame(&mut self) {
        self.frame = true;
    }

    pub fn set_timer(&mut self, after: std::time::Duration) -> crate::TimerId {
        self.timers.set(self.id, after)
    }

    pub fn cancel_timer(&mut self, id: crate::TimerId) {
        self.timers.cancel(id);
    }

    pub fn open_popup(&mut self, spec: PopupSpec) {
        let owner = self.id;
        self.surfaces
            .push(SurfaceRequest::OpenPopup { owner, spec });
    }

    pub fn close_child_popups(&mut self) {
        self.surfaces.push(SurfaceRequest::CloseChildren);
    }

    pub fn finish_popup(&mut self, r: PopupResult) {
        self.surfaces.push(SurfaceRequest::PopupResult(r));
    }

    pub fn request_focus(&mut self) {
        self.focus_me = true;
    }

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditCmd {
    Copy,
    Cut,
    Paste,
    SelectAll,
    Undo,
    Redo,
}

pub struct PaintCx<'a, 'p> {
    pub painter: &'a mut Painter<'p>,
    pub theme: &'a Theme,
    pub text: &'a mut TextSystem,

    pub(crate) env: &'a Env,

    pub(crate) id: WidgetId,
    pub(crate) waiting: &'a mut Vec<(WidgetId, IconKey)>,
    pub scale: f32,
    pub bounds: Bounds,

    pub px: PxRect,
    pub focused: bool,
    pub hovered: bool,
    pub pressed: bool,

    pub window_focused: bool,

    pub rtl: bool,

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
            l.fg = self.theme.tokens.colors.muted;
            l.bg_hover = l.bg;
            l.bg_pressed = l.bg;
        }
        l
    }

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

    pub fn tone(&self, look: &Look, tone: crate::theme::Tone) -> rot_theme::Rgba {
        if self.disabled {
            return look.muted;
        }
        self.theme.tone(look, tone)
    }

    pub fn line(&self, logical: f32) -> i32 {
        crate::geom::line_px(logical, self.scale)
    }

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

pub trait Widget: Any {
    fn measure(&mut self, _cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        Measured::default()
    }

    fn chrome(&mut self, _cx: &mut MeasureCx<'_>) -> Chrome {
        Chrome::default()
    }

    fn arrange(&self, _own: &mut crate::Layout) {}

    fn child_layout(&self, _index: usize, _child: &mut crate::Layout) {}

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>);

    fn frame(&mut self, _cx: &mut Cx<'_>, _t: crate::FrameTime) {}

    fn timer(&mut self, _cx: &mut Cx<'_>, _id: crate::TimerId) {}

    fn changed(&mut self, _cx: &mut Cx<'_>) {}

    fn input(&mut self, _cx: &mut Cx<'_>, _ev: &Input) -> bool {
        false
    }

    fn global_key(&mut self, _cx: &mut Cx<'_>, _k: &KeyPress) -> bool {
        false
    }

    fn child_picked(&mut self, _cx: &mut Cx<'_>) {}

    fn stack_page(&self) -> Option<usize> {
        None
    }

    fn child_shown(&self, index: usize) -> bool {
        self.stack_page().is_none_or(|p| p == index)
    }

    fn cycles_panes(&self) -> bool {
        false
    }

    fn native_surface(&self) -> bool {
        false
    }

    fn wants_global_keys(&self) -> bool {
        false
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        None
    }

    fn focusable(&self) -> bool {
        false
    }

    fn is_default(&self) -> bool {
        false
    }

    fn claims_press(&self, _button: u32) -> bool {
        false
    }

    fn press_feedback(&self) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        CursorShape::Default
    }

    fn invalidate(&mut self) {}

    fn access(&self) -> Access {
        Access::default()
    }

    fn tooltip(&self) -> Option<(String, Bounds)> {
        None
    }

    fn ime(&self) -> Option<ImeState> {
        None
    }
}

#[derive(Clone, Debug, Default)]
pub struct Container {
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
