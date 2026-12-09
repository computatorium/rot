# rot-ui and shared-service gaps for the application suite

What the ten app plans need that the toolkit and shared crates lack. One
builder builds all of it, in the checkpoint order at the end, before (or
just ahead of) the app builders. One canonical widget or API per need;
nothing app-specific goes in here. Every item lists its consumers. Close
or shrink the matching `ROT-GAP` rows (`ui-rich-text`, `ui-containers`,
`ui-inputs`, `ui-dialogs`, `ui-dnd`) in the same commit as the code.

Rules carried over: behaviour, measure and paint stay apart per widget;
colours, fonts and spacing only from `Theme`/`Look`; no timers inside
widgets (the app drives time); virtualize anything that can be long;
AccessKit nodes for everything focusable; exact-pixel tests for new
drawing at scales 1 and 1.5, model tests for new maths. Refactor over
patch: where a gap exposes a weak existing piece (e.g. Explorer-local
modules that are really shared), move and fix it instead of copying.

## rot-ui

**G1 Window requests** (Editor, Reader, Image, Media). Toplevel state the
app controls; idle inhibit via `zwp_idle_inhibit_manager_v1` on the main
surface (ignored with one log line when not offered).
```rust
impl Ui { pub fn set_title(&mut self, t: impl Into<String>); pub fn set_fullscreen(&mut self, on: bool);
          pub fn inhibit_idle(&mut self, on: bool); }
Event::WindowState { fullscreen: bool, maximized: bool }   // from xdg_toplevel configure
```

**G2 Overlay layout** (Media controls over video, Image/Reader overlays).
```rust
Layout::overlay()                       // every child gets the container's inner bounds…
Layout::anchor(x: Align, y: Align)      // …placed at its measured size by this child-side anchor
                                        // (Stretch = fill that axis); later children paint above
                                        // and are hit first
```

**G3 SplitPane** (closes part of `ui-containers`; all apps with sidebars).
```rust
SplitPane::new(Direction) .position(f32 /*first child, logical px*/) .min(f32, f32)
  .collapsed(bool)       // first child hidden, divider gone
fn position(&self) -> f32; fn set_position(&mut self, p: f32) -> bool; fn set_collapsed(&mut self, c: bool) -> bool
// exactly two children; 1 px separator line, 6 px grab zone, CursorShape::ResizeCol/ResizeRow (add),
// keyboard: F6 moves focus to the other pane; Event::Changed(id) on drag end (app persists)
```

**G4 Dynamic, closable Tabs** (Editor, Reader).
```rust
Tabs::closable(self, bool) -> Tabs;   fn insert(&mut self, i: usize, title) ; fn remove(&mut self, i: usize)
fn set_tooltip(&mut self, i: usize, t: Option<String>)        // full path on hover
Ui::insert(parent, index, w, layout) -> Id<W>                  // add a page at an index
Event::TabCloseRequested(WidgetId, usize)                      // × button, middle click
// strip overflow: scroll arrows + a "»" MenuPanel listing all titles
```

**G5 TextArea** (closes `ui-rich-text` editor part; Editor, Calculate,
Calendar notes, Secrets notes). Rope buffer (`ropey`), only visible lines
shaped (rot-text, mono or UI font), optional soft wrap, gutter with line
numbers, current-line band, IME, clipboard, primary selection, drag
selection, double/triple click, undo/redo with the `EditKind` grouping of
`edit.rs` (generalized from `String` to a rope-backed `History`, one
implementation for both widgets).
```rust
TextArea::new() .mono(bool) .wrap(bool) .line_numbers(bool) .read_only(bool) .tab_width(u8)
  .insert_spaces(bool) .auto_indent(bool) .auto_close(bool) .show_whitespace(bool) .margin(u16)
fn text(&self) -> String; fn rope(&self) -> &ropey::Rope; fn set_text(&mut self, s: &str) // clears history
fn edit(&mut self, r: Range<usize>, s: &str)          // undoable programmatic edit (one step)
fn group(&mut self, f: impl FnOnce(&mut TextArea))    // many edits = one undo step (Replace All)
fn caret(&self) -> usize; fn line_col(&self) -> (usize, usize); fn selection(&self) -> Range<usize>
fn select(&mut self, r: Range<usize>); fn scroll_to(&mut self, byte: usize, center: bool)
fn is_modified(&self) -> bool; fn mark_saved(&mut self); fn undo/redo/can_undo/can_redo
fn set_highlighter(&mut self, h: Option<Box<dyn Highlighter>>)
fn set_marks(&mut self, m: Vec<(Range<usize>, Mark)>) // Mark::{Match, CurrentMatch, Bracket, Error}
fn set_annotations(&mut self, a: Vec<(usize /*line*/, String, Tone)>) // right-aligned virtual text
fn zoom(&mut self, steps: i8); fn share_buffer(&self) -> TextArea      // second view, same rope+history
pub trait Highlighter { fn edited(&mut self, first_line: usize);       // drop state from this line
  fn spans(&mut self, rope: &Rope, line: usize) -> Vec<(Range<usize> /*in line*/, SynRole)>; }
pub enum SynRole { Plain, Keyword, Type, Function, String, Number, Constant, Comment, Operator,
                   Punctuation, Variable, Attribute, Tag, Escape, Error }
Theme::syntax(SynRole) -> (Rgba, bold: bool, italic: bool)            // from Tokens.ansi + muted/urgent
// Events: Changed(id) after edits; SelectionChanged(id, line) on caret moves; Key for unhandled keys
```

**G6 FindBar + Matcher** (Editor, Reader).
```rust
FindBar::new() .replace(bool) .options(FindOpts { case: bool, word: bool, regex: bool, in_selection: bool })
fn query(&self) -> &str; fn replacement(&self) -> &str; fn opts(&self) -> FindOpts
fn set_count(&mut self, c: Option<(usize, usize)>)   // "3 of 17"; Some((0,0)) = "No matches" (Urgent)
// Event::Changed(id) on query/option change; Event::Command("find_next"|"find_previous"|"replace"
// |"replace_all"|"find_close"): Enter, Shift+Enter, Esc
pub struct Matcher; Matcher::new(query, FindOpts) -> Result<Matcher, String>  // regex crate; literal
fn find_iter<'a>(&'a self, hay: &'a str) -> impl Iterator<Item = Range<usize>>  // escaped unless regex
fn expand(&self, hay: &str, m: Range<usize>, replacement: &str) -> String       // $1 captures
```

**G7 Canvas** (closes `ui-rich-text` canvas; Reader pages, Calendar
week/day, Fonts glyph grid, ImageView internals).
```rust
pub trait CanvasDelegate: 'static {
  fn content_size(&mut self, viewport: (f32, f32)) -> (f32, f32);
  fn paint(&mut self, cx: &mut PaintCx<'_, '_>, offset: (f32, f32));   // painter clipped to the viewport
  fn input(&mut self, cx: &mut Cx<'_>, ev: &Input, at: Option<Point> /*content coords*/) -> bool { false }
  fn cursor(&self, _at: Point) -> CursorShape { CursorShape::Default }
  fn access(&self) -> Access { Access::default() }
}
Canvas::new(d) .focusable(bool)
fn delegate(&self) -> &D; fn update<R>(&mut self, f: impl FnOnce(&mut D) -> R) -> R  // relayout + repaint
fn offset(&self) -> (f32, f32); fn set_offset(&mut self, x: f32, y: f32); fn viewport(&self) -> Bounds
fn scroll_into_view(&mut self, b: Bounds)
// both scrollbars (thin, as List); wheel/PageUp/PageDown/arrows scroll unless the delegate consumed
// the input; Ctrl+wheel always goes to the delegate (zoom); damage = whole viewport or
// Canvas::damage_content(Bounds) for partial updates
```

**G8 ImageView** (closes `ui-rich-text` image view; Image). Built on G7.
```rust
pub enum Fit { Window, Width, Actual, Zoom(f32) }
ImageView::new() .checker(bool)
fn set_image(&mut self, img: Option<Image>); fn set_fit(&mut self, f: Fit); fn zoom(&self) -> f32
fn zoom_by(&mut self, factor: f32, around: Option<Point>)
fn set_crop(&mut self, on: bool, ratio: Option<(u32, u32)>); fn crop(&self) -> Option<IRect> // image px
// drag pans; Ctrl+wheel zooms at the pointer; minification uses a box-filtered mip chain cached per
// image (bilinear only within 2×); Event::Changed(id) on zoom change; Event::Activated(id, 0) on
// double click
```

**G9 VideoSurface** (Media). A `wl_subsurface` placed *below* the window
surface, desynchronized, input region empty; the widget paints a
transparent hole (`Painter::clear`) so the video shows through and
overlay widgets (G2) draw above it. rot-ui switches `wayland-backend` to
`client_system` (libwayland-client) for every app so native pointers exist.
```rust
VideoSurface::new()                         // focusable; double click → Activated(id, 0)
Event::SurfaceReady(WidgetId, NativeSurface)          // after first layout
Event::SurfaceResized(WidgetId, (u32, u32) /*physical px*/, f32 /*scale*/)
pub struct NativeSurface { pub display: *mut c_void /*wl_display*/, pub surface: *mut c_void /*wl_surface*/ }
// position = widget bounds (logical, set on parent commit), size via wp_viewport destination
```

**G10 DateGrid** (Calendar month + mini month; DateEdit popup).
```rust
DateGrid::new(year: i32, month: u8) .compact(bool) .week_numbers(bool) .first_weekday(Weekday)
fn set_month(&mut self, y: i32, m: u8); fn month(&self) -> (i32, u8)
fn selected(&self) -> CivilDate; fn select(&mut self, d: CivilDate); fn set_today(&mut self, d: CivilDate)
fn set_items(&mut self, items: BTreeMap<CivilDate, Vec<DayItem>>)   // DayItem { key: u64, text, tone }
// compact: day numbers + one dot when a day has items; full: chips, "+N more"; adjacent-month days
// muted; arrows/Home/End/PageUp/PageDown; Event::SelectionChanged(id, 0), Activated(id, 0) (Enter,
// double click a day), RowActivated(id, key) (chip), RowContext(id, Option<key>, point),
// Changed(id) when the month changes. Weekday names and first day from S2.
```

**G11 DateEdit, TimeEdit** (closes date/time in `ui-inputs`; Calendar, Clock).
```rust
DateEdit::new(CivilDate)   fn value(&self) -> CivilDate; fn set_value(..)  // locale short format text
                           // + button opening a WidgetPopup with a compact DateGrid; Changed(id)
TimeEdit::new(h: u8, m: u8) .seconds(bool) .clock(Clock::Locale | H24 | H12)
                           fn value(&self) -> (u8, u8, u8); fn set_value(..) // segments, Up/Down per
                           // segment, digits typed; Changed(id)
```

**G12 ColorPicker, ColorButton** (closes colour in `ui-inputs`; Color,
Calendar).
```rust
ColorPicker::new(Rgba) .alpha(bool)  fn value(&self) -> Rgba; fn set_value(&mut self, c: Rgba)
// saturation/value square (2D drag, arrows ±1 %, Shift ±10 %), hue strip, alpha strip over a
// checker, hex TextInput, R G B (A) SpinBoxes; Changed(id) while dragging, Submitted(id) on release
ColorButton::new(Rgba) .alpha(bool)  // swatch button; popup with a ColorPicker; Changed(id)
```

**G13 FileDialog** (closes `ui-dialogs` file part; Media, Editor, Image,
Reader, Calculate, Calendar, Fonts, Color). Native dialog built from
`SplitPane`, `List` (places: Home, XDG user dirs from
`~/.config/user-dirs.dirs`, `/`, mounted removable media), `Breadcrumbs`
(Ctrl+L → path `TextInput` with completion), `Table` (name, size,
modified; folders first; type-ahead), filter `ComboBox`, name field in
save mode, Ctrl+H hidden files, overwrite confirm.
```rust
FileDialog::open() .multiple(bool) | FileDialog::save(suggested_name) | FileDialog::folder()
  .title(..) .start(PathBuf) .filter(name, &["*.pdf", "*.epub"])
Ui::open_file_dialog(spec) -> DialogId     // → Event::DialogClosed(id, r); r.paths() -> Vec<PathBuf>
Value::Paths(Vec<PathBuf>)                 // new dialog value kind
```

**G14 Drop target** (part of `ui-dnd`; Media, Editor, Image, Reader, Fonts).
```rust
Ui::accept_drops(id, &["text/uri-list", "text/plain"])
Event::Dropped(WidgetId, ClipData)                 // read off-thread like paste
pub fn uri_list_paths(bytes: &[u8]) -> Vec<PathBuf> // file:// only, percent-decoded
```

**G15 Row thumbnails** (Image filmstrip/browser, Reader thumbnails, Media
covers, Color swatches; Explorer can adopt).
```rust
trait TableModel { fn thumbnail(&self, row: usize) -> Option<Image> { None } }
// IconGrid draws it instead of icon(), aspect kept, centred; Table draws it at row height in the
// first column; apps update with rows_changed when a thumbnail arrives
```

**G16 Slider marks and release** (Media seek bar chapters).
```rust
Slider::marks(self, Vec<f64>) -> Slider; fn set_marks(&mut self, m: Vec<f64>) -> bool
// ticks on the track; Event::Submitted(id) when a drag or key adjustment ends
```

## Shared crates

**S1 `rot_sys::watch`**: move `apps/rot-explorer/src/watch.rs` (Batcher,
Watcher) into rot-sys unchanged in behaviour, extend `watch(dirs:
Vec<PathBuf>, recursive_depth: usize, sink)`; Explorer switches to it.
(Media, Editor, Image, Reader, Calendar, Fonts.)

**S2 `rot_core::locale`** (Clock, Calendar, G10, G11): `CivilDate { year,
month, day }` (with `days_from_civil` from `fmt`, weekday, add_days,
add_months), `Weekday`, `first_weekday()`, `month_name(m, short)`,
`weekday_name(w, short)`, `uses_24h()`, `format_date(d, DateStyle)`,
`format_time(h, m, s: Option<u8>)` from `nl_langinfo` after
`setlocale(LC_TIME, "")` once (OnceLock); pure fallbacks (C locale) tested.

**S3 `rot_desktop::notify` actions** (Clock, Calendar).
```rust
pub struct Notification { app, summary, body, icon, actions: Vec<(String, String)>,
                          urgency: Urgency, resident: bool, timeout_ms: i32 }
pub fn show(n: &Notification) -> Result<u32>; pub fn close(id: u32) -> Result<()>
pub fn wait_action(id: u32, timeout: Duration) -> Result<Option<String>> // ActionInvoked/Closed
```

**S4 `rot_desktop::launch::open_uri(uri: &str)`** (Reader, Calendar,
Image): `file:` → `open_path`; other schemes → `x-scheme-handler/<scheme>`
default app from `mimeapps.list`, else `xdg-open`.

**S5 `rot_desktop::thumbs`** (Image, Media; Explorer later): freedesktop
thumbnail spec: `lookup(path, Size::{Normal, Large, XLarge}) -> Option<PathBuf>`
(md5 of the file URI, `Thumb::URI`/`Thumb::MTime` checked), `store(path,
size, &Image)` (PNG with those text chunks, atomic, 0600), `fail(path)`
(`fail/rot/`).

**S6 `rot_desktop::secrets`** (Secrets, Calendar): thin async client over
the `secret-service` crate (zbus 5, `rt-async-io-crypto-rust`, DH
session): `store(label, attrs, &Secret)`, `lookup(attrs) ->
Option<Secret>`, `delete(attrs)`, and for Secrets: `collections()`,
`items(collection)`, `unlock/lock(paths)` completing provider prompts,
`create_collection(label)`, `set_default(path)`, item get/set; signal
stream for changes.

**S7 rot-text fonts** (Fonts).
```rust
TextSystem::families(&mut self) -> Vec<Family { name, faces: Vec<Face { style, weight: u16,
                     italic: bool, path: PathBuf, index: u32 }> }>
TextStyle::family(self, name: &str) / weight(u16) / italic(bool) / features(&[([u8; 4], bool)])
TextSystem::add_font_file(&mut self, p: &Path) -> Result<Vec<String>>  // preview uninstalled files
TextSystem::reload_fonts(&mut self)                                   // after fc-cache
LookOverride::font(TextStyle)                                          // per-instance face (Label)
```
The theme rule stays: only an app whose subject is fonts names families.

**S8 `rot_theme::Rgba` colour spaces** (Color, G12): `to_hsv/from_hsv`,
`to_hsl/from_hsl`, `to_oklab/oklch` and back, `to_lab` (D65),
`parse_css(&str)` (hex 3/4/6/8, `rgb[a]()`, `hsl[a]()`, `oklch()`, names),
`to_css(Format)`. One implementation; the theme's own maths reuses it.

**S9 `rot_desktop::trash`**: move Explorer's freedesktop Trash module
(`apps/rot-explorer/src/trash.rs`) into rot-desktop; Explorer switches
to it. (Image, Calculate, Fonts.)

## Build order (checkpoints = commits)

A. G1, G2, G3, G4, G14, G16, S1, S4, S9 — "rot-ui: window requests,
   overlay, split pane, closable tabs, drop target; shared watch/trash".
B. G7, G8, G15, G6, G13, S5 — "rot-ui: canvas, image view, thumbnails,
   find bar, file dialog". Unblocks Image and Reader.
C. G5 (+ `History` generalization, `Theme::syntax`) — "rot-ui: TextArea".
   Unblocks Editor and Calculate.
D. S2, G10, G11, S8, G12, S3, S6 — "dates, colours, notifications,
   secrets". Unblocks Clock, Calendar, Color, Secrets.
E. G9 (+ `client_system`), S7 — "rot-ui: video surface; rot-text font
   enumeration". Unblocks Media and Fonts.

Each checkpoint: `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test -p rot-ui -p rot-text -p rot-desktop -p rot-sys -p rot-core
-p rot-theme`, ARCHITECTURE "As built" + Gaps rows updated.
