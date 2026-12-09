# The Rot core: one designed system for text, UI, layout and the frame

Review date: 2026-12-09, branch `arch-foundation` at `c576980` (rot-clock
merged). I read the code itself: `crates/rot-ui`, `rot-text`, `rot-layout`,
`rot-theme`, `rot-core`, `rot-sys`, `rot-desktop`, `apps/rot-shell` and
`apps/rot-wm`'s render loop. I compared the design with Masonry/Xilem, Iced,
Druid, GTK4 and Flutter's render objects.

This plan **supersedes `docs/plans/ux-cohesion.md` WP2 and WP10**. The core
packages C1–C9 run **before** ux-cohesion Batch 2. C10–C12 then take the
place of WP10 and run before ux Batch 3 (see §6).

## 1. Verdict: three missing core pieces, not a wrong architecture

The owner's suspicion is half right. The **skeleton is sound**: the retained
arena with generational typed ids, the imperative update API, input routing,
per-buffer damage (buffer age), the calloop platform loop, the text stack
choice (parley/fontique/swash), the theme tokens, the system crates and the
compositor's render loop. The allocation findings, the gaps and the shell's
private toolkit are symptoms of **three core pieces that were never built**:

1. **A real layout engine.** `rot-ui/src/layout.rs` is a one-pass
   approximation. It has no min/max-content, no constraint caching and no
   baselines, and it re-measures the whole tree on every change, including
   scrolling.
2. **One cache discipline with one owner of shared resources.** Each
   `Ui` owns its own `TextSystem`. Every widget invents its own text cache,
   and the icon cache decodes synchronously in `paint` under a global mutex.
3. **A frame clock.** There are no widget timers and no animation frames.
   Apps tick progress by hand, and nothing animates.

Because those pieces are missing, `rot-shell` grew a second,
immediate-mode toolkit inside two widgets. Build the three pieces and that
private toolkit goes away.

### Verdict per area

| # | Area | Verdict | Evidence (file:line) |
|---|---|---|---|
| 1 | Tree, ids (`Slot` arena, `WidgetId{index,generation}`, `Id<W>`) | **SOUND** | `widget.rs:24-83`, `ui.rs:182-251`. Generational ids and typed handles are what Masonry's `WidgetId`/`WidgetMut` and Druid's `WidgetPod` do too. |
| 2 | App state → widgets (`App::event/message`, `Ui::update(id, f) -> bool`, `Waker`) | **SOUND model, FIXABLE flags** | `ui.rs:372-385`: `update` already skips no-ops (Masonry's `edit_widget` model), but any change sets the one global `needs_layout`. `get_mut` (`ui.rs:391-400`) always relayouts. There is no paint-only change. |
| 3 | Layout (`layout.rs`, `Ui::measure/arrange`) | **WRONG** | `layout.rs:1-7`: "one pass … no constraint iteration". `ui.rs:1042-1116`: rows measure children with no width, so text in a row never wraps. Only a max width flows down (`widget.rs:757`). Grids are equal columns only (`layout.rs` `grid`). The flex grow clamp is single-pass (`layout.rs:281-287`): no CSS freeze loop. There is no baseline alignment, so the label/control offset in ux-cohesion A (`label.rs:86-91`) has no fix. `needs_layout` re-measures **every** node (`ui.rs:965-977`), and scrolling sets it (`ui.rs:1420,1845-1846`). Every measure and arrange allocates `Vec`s (`ui.rs:464,1067,1086,1094,1137`). |
| 4 | Paint pass | **FIXABLE** | `ui.rs:1289-1295` walks the whole tree once **per damage rect**. `ui.rs:1336` clones `children` per node per paint. `ui.rs:1366` clones the scrollbar `Look` per node. The disabled state is re-derived by walking ancestors. |
| 5 | Damage, buffers, frame gating (`geom::Damage`, `wayland/win.rs`) | **SOUND** | `win.rs:144-235`: each buffer keeps the damage it has not seen (`stale`), which is buffer age done right. Only new damage goes to `damage_buffer`, and a frame callback gates every commit. The one flaw is that `Damage` is heap-backed (`geom.rs:135`). |
| 6 | Caches | **WRONG (no discipline)** | Five ad-hoc caches. `widgets/mod.rs:241` `TextCache` allocates a `String` per miss. `label.rs:62-80` keys on width, but measure passes the available width and paint passes `bounds.w`, so it thrashes. `table.rs:551-552` has private `HashMap`s. `image.rs:196-202` allocates a `String` key per lookup and evicts in O(n) (`order.remove(0)`). `rot-text/src/cache.rs:165` sorts every key on eviction. `theme.rs:467` `text_style()` clones a `Vec<String>` per call, and `widget.rs:529,698` clones `Look` per call. |
| 7 | Images and icons | **WRONG** | `widgets/icon.rs:89` → `image::icon` (`image.rs:223`): theme lookup and PNG/SVG decode run **inside `paint`**, on the UI thread, under a global `Mutex`. `paint.rs` `Painter::image` resamples on every paint. `apps/rot-explorer/src/model.rs:371-380` stats the icon theme per row on the UI thread. Only Explorer and Launch install a resolver at all. |
| 8 | Event routing, focus, keyboard | **SOUND, small FIXABLE** | `ui.rs` input section: pointer capture on press, non-left presses and scroll bubble to ancestors, and keys go global shortcuts → global-key widgets → focused widget and ancestors → focus-scoped shortcuts → Tab → Escape. That matches GTK4's capture/target/bubble in practice. Fix `global_keys.clone()` per key (`ui.rs:1866`) and the O(n) `scrollbar_at` scan (`ui.rs:1393`). |
| 9 | Timers and animation | **WRONG (absent)** | `wayland/mod.rs:20`: "no timers run unless a key repeats". `Progress::tick`/`StatusBar::tick` exist, but no app calls them, so indeterminate progress never moves. The tooltip delay is a special timer in `wayland/popups.rs`. Widgets cannot ask for a frame or a timer. |
| 10 | Accessibility | **FIXABLE** | `a11y.rs:98` rebuilds and sends the **full** tree. `ui.rs:1653-1664` marks a11y dirty on every repaint (hover rebuilds the tree). AccessKit takes incremental `TreeUpdate`s, so the model fits once per-node dirty bits exist. |
| 11 | Platform layer (sctk + calloop, popups and dialogs as surfaces) | **SOUND, FIXABLE ownership** | `wayland/mod.rs:159,266`, `popups.rs:223`, `dialogs.rs:76`: `TextSystem`s are pooled and lent between `Ui`s because each `Ui` owns one by value, so the shell holds several font collections and glyph caches. Subpixel AA is never configured (gap `text-subpixel-config`). |
| 12 | `Painter` (exact CPU fills, tiny-skia paths, glyph blit) | **SOUND** | `paint.rs`. Remaining fixes: image resampling moves out (item 7), and pixel loops get iterators (indexing lint). |
| 13 | rot-text | **SOUND base, FIXABLE engine** | The base is right: fontique+Fontconfig fallback, parley shaping/bidi/line breaking, swash raster with a bounded glyph cache, an alloc-free draw path (`raster.rs` reuses `placed`), color emoji (`raster.rs:190-192`), editing geometry (`layout.rs` `hit`/`caret`/`selection_rects`/`move_caret`) and preedit in the widgets. Missing: retained or cached shaping (`lib.rs:250-350` builds a new parley layout on every call), width re-breaking, min/max-content widths, elision that shapes O(log n) `format!`ed strings (`lib.rs:377-410`), spans limited to weight/italic/color, no locale for script fallback (CJK picks a font arbitrarily), dictionary breaks off (gap). |
| 14 | rot-theme (tokens, palettes, colour spaces) | **SOUND** | Pure, typed errors (`error.rs`). The only cost is in rot-ui's `Theme` use (row 6). |
| 15 | rot-layout (WM geometry) | **SOUND, one duplicate** | Pure and deterministic (`lib.rs:1-33`). `geom.rs:150-160` re-implements the edge-snapping rule of `rot-ui/src/geom.rs` with a different `PxRect` shape. |
| 16 | rot-core / rot-sys (config, process, errors) | **SOUND, two duplicates** | `config.rs:1-6`: parse → migrate → validate, with `Live` keeping the last good config. `process.rs:1-6`: argv only, no shell. anyhow+context at the edges, thiserror in pure crates. Duplicates: **three date/time implementations** (`rot_core::locale` `CivilDate` plus libc `localtime_r` in `fmt.rs:144`, `jiff` in rot-clock, libc `strftime` in `rot-shell/src/modules.rs:289` and `calendar.rs:83`), and **two inotify wrappers** (`rot-ui/src/watch.rs`, `rot-explorer/src/watch.rs`). |
| 17 | rot-desktop | **SOUND** | One implementation per concern (`lib.rs:1-20`). Its icon lookup becomes the image loader's resolver. |
| 18 | rot-shell rendering | **WRONG** | `shell.rs:341-456` (`paint_bar`) and `:539-` (`paint_notes`) form a private immediate-mode toolkit with its own `TextSystem` (`shell.rs:180`), theme copy, icon loader (`icons.rs`), `blit`, hit-testing and layout (`modules.rs` `layout`). It shapes every segment twice per paint. The calendar duplicates `DateGrid`. |
| 19 | rot-wm render loop | **SOUND** | `render.rs:1-14`: element ids stay stable across frames for smithay's damage tracker. `backend/udev.rs:957-1124`: rendering is vblank-driven and on demand, with empty-frame estimation. Titles are cached (`titles.rs`). |
| 20 | ~400 indexing sites (`ROT-GAP(indexing-lint)`) | **FIXABLE debt** | Lint debt, not a model problem: rot-ui ≈284, settings ≈184, shell ≈83, explorer/monitor ≈45 each. Each package below converts the files it rewrites, and C12 flips the lint. |

**Rewrite only where the model is wrong:** layout (taffy), the cache and
resource ownership (`Env`), the image pipeline, the frame clock and the
shell's rendering. Everything else is a local refactor. The app-facing API
(`Ui::add/update/get_mut/set_layout`, the `Layout` builder, `Event`, `App`,
`Waker`) stays source-compatible. Apps use only the `Layout` builder
methods (`grow`, `align`, `gap`, `width`, `shrink`, `pad`, `align_self`,
`max_w`) and no `impl Widget` outside rot-shell. The `Widget` trait itself
changes in two methods (`measure`, `inset` → `chrome`). Only rot-ui and
rot-shell implement it, and both are migrated here.

## 2. Shared vocabulary (every crate, every package)

Each package's acceptance includes "conforms to §2". A reviewer rejects any
package that adds a second implementation of anything listed here.

| Concern | The one rule | Owner |
|---|---|---|
| **Ids** | Nodes: `WidgetId{index:u32, generation:u32}`, typed `Id<W>`; a stale id is a no-op, never a panic. Surfaces: `SurfaceId`; outputs: `OutputId`; timers: `TimerId(u64)`. Cache keys are `Copy + Hash` values, and a lookup never allocates: strings are hashed or interned (`Arc<str>`), never `to_string()`ed to look up. | rot-ui, rot-base |
| **Units** | *Logical px* (`f32`) in every widget/app API, stored as **edges** (`Bounds{x0,y0,x1,y1}`). *Physical px* (`i32`, `PxRect` edges) only in `Painter`, damage, buffers and glyph raster. `scale: f32` per surface (fractional). Logical → physical goes **only** through `rot_base::px` (round half away from zero, computed in f64) on each edge, never on sizes. rot-text shapes at physical size and reports logical. rot-layout/rot-wm use f64 logical with the same `px`. | rot-base |
| **Errors** | Pure crates return typed `thiserror` errors; glue and apps use `anyhow` with context. The UI thread never panics (workspace lints) and **never blocks on I/O**: file, icon, `stat` and D-Bus work runs in `Waker::spawn_job` workers or the image loader. Failures reach the user as an `Event`, `StatusBar` text or a notification. Clients log to stderr as `"<component>: …"`, rot-wm through `tracing`. | rot-core, rot-ui |
| **Config and reload** | One pipeline: parse → migrate → validate → swap. A failed reload keeps the last good value (`rot_core::config::Live`) and reports. Triggers come from **one** inotify `rot_core::watch::Watcher` on the event loop (apps: `App::theme_changed/config_changed`; rot-wm: IPC `reload`/SIGHUP). Appearance only through `rot_core::appearance`. | rot-core |
| **Time** | **jiff** is the only calendar/zone/DST implementation. `rot_core::locale` provides only *presentation* (names, first weekday, 12/24 h, date/time patterns) over jiff values. No `libc::localtime_r`/`strftime` anywhere. | rot-core (C5) |
| **Loop** | One calloop loop per process. Sources: the Wayland fd, the `Waker` channel, the image-loader channel, the inotify fd, **one** re-armed timer for the earliest deadline, and frame callbacks. Nothing polls. With no damage, no animation and no deadline, the process sleeps in `epoll`. | rot-ui platform |
| **Frame** | input → route → update → timers/animation → layout → paint → commit (§3.4), and only when something is dirty. | rot-ui |
| **Caching** | Every cache (a) belongs to the per-thread `Env` or to one widget, (b) is keyed by `Copy` values, (c) is bounded **in bytes** by `rot_base::Lru`, (d) is invalidated by **epoch** (theme epoch, scale, font generation) stored in the entry, never by chains of `clear()`, (e) reports stats through `rot_base::stats`. Nothing slow is computed in `paint`: misses either cost bounded CPU (shaping one string, scaling one image once) or go to a worker that delivers the result and damages the requester. | rot-base, rot-ui |
| **Dirty state** | Per node: `STYLE` (layout description changed), `LAYOUT` (intrinsic size may have changed), `PLACE` (position or scroll only) and `ACCESS`. Paint dirtiness is **damage** in physical px, not a flag. | rot-ui |

## 3. Target core design

### 3.1 Crates and ownership

```
rot-base   (new, no deps)  units (Bounds, PxRect, px, snap, line_px), Damage (fixed capacity),
                           Lru (byte-bounded, O(1)), stats (thread-local counters), CountingAlloc (feature)
rot-text   parley + fontique + swash; Paragraph (retained), TextCache (shared), GlyphCache — on rot-base
rot-ui     Env (per thread) ─ TextSystem, Theme+epoch, ImageStore, Timers
           Ui (per surface) ─ arena of Node, taffy caches, paint order, damage, dirty sets
           platform (wayland/) ─ one State: windows, buffers, calloop sources
rot-core   config/Live, appearance, locale (presentation over jiff), watch (one inotify), fmt
rot-layout WM geometry (f64), snapping via rot_base::px
```

`Env` is `Rc`, one per thread (`Env::current()`), and every `Ui` on the
thread holds a clone: main window, popups, dialogs and every shell bar.
`Ui::new(&tokens)` keeps its signature. That is what makes the system "one
font collection, one glyph cache, one theme per app".

### 3.2 Data structures

```rust
// rot-ui/src/ui/tree.rs
struct Node {
    parent: Option<WidgetId>,
    children: Vec<WidgetId>,          // structure; never cloned in a pass
    widget: Box<dyn Widget>,
    layout: Layout,                   // app-facing description (unchanged builder)
    style: taffy::Style,              // derived from layout + chrome + hidden/page; synced when STYLE
    chrome: Chrome,                   // container widgets: insets and minimum (replaces inset())
    cache: taffy::Cache,              // constraint cache (9 measure slots + final)
    local: taffy::Layout,             // unrounded, parent-relative
    bounds: Bounds, px: PxRect, clip: PxRect,   // absolute, from the place pass
    scroll: f32, content_h: f32,
    dirty: Dirty,                     // STYLE | LAYOUT | PLACE | ACCESS
    flags: Flags,                     // hidden, disabled, eff_disabled, focusable, global_keys, native, animating
    look: Option<LookOverride>, tooltip: Option<String>, name: Option<String>,
}
pub struct Ui {
    env: Rc<Env>, seen_epoch: u64,
    slots: Vec<Slot>, free: Vec<u32>, root: WidgetId,
    order: Vec<PaintEntry>,           // flattened paint order, rebuilt on structure/visibility/place
    damage: rot_base::Damage,         // ≤ 8 rects inline, no heap
    timers: BinaryHeap<Reverse<(Instant, TimerId, WidgetId)>>, animating: Vec<WidgetId>,
    scratch: Scratch,                 // reused Vecs lent to Cx (repaint rects, focus chain)
    …input state as today…
}
struct PaintEntry { slot: u32, clip: PxRect, disabled: bool, kind: EntryKind /* Node | ScrollBar */ }
```

**Widget contract (final).** Only `measure` and `inset` change shape.
Everything else is kept or added with a default.

```rust
pub enum Avail { Exact(f32), AtMost(f32), MinContent, MaxContent }
pub struct Constraint { pub width: Avail, pub height: Avail }
pub struct Measured { pub w: f32, pub h: f32, pub baseline: Option<f32> }
pub struct Chrome { pub inset: [f32; 4], pub min: (f32, f32) }
pub struct MeasureCx<'a> { pub theme: &'a Theme, pub text: &'a mut TextSystem, pub scale: f32, … }  // no queues

trait Widget {
    fn measure(&mut self, cx: &mut MeasureCx, c: Constraint) -> Measured;  // leaves
    fn chrome(&mut self, cx: &mut MeasureCx) -> Chrome;                    // containers with own drawing
    fn paint(&mut self, cx: &mut PaintCx);                                 // unchanged
    fn input(&mut self, cx: &mut Cx, ev: &Input) -> bool;                  // unchanged
    fn frame(&mut self, cx: &mut Cx, t: FrameTime) {}                      // after cx.request_frame()
    fn timer(&mut self, cx: &mut Cx, id: TimerId) {}                       // after cx.set_timer()
    // stack_page, focusable, access, tooltip, ime, cursor, invalidate, … unchanged
}
pub enum Change { None, Paint, Layout }      // impl From<bool>: true → Layout
pub fn update<W, C: Into<Change>>(&mut self, id: Id<W>, f: impl FnOnce(&mut W) -> C) -> bool;
```

**Invariants**

- **I1:** No reentrancy. No widget method runs while another widget method of
  the same `Ui` runs. `Env` `RefCell` borrows are taken only by top-level
  `Ui` methods and never held across `App` callbacks. A failed borrow
  skips that frame and bumps `stats::ENV_REENTRY`, which tests assert is 0.
- **I2:** `measure` and `chrome` are pure toward the app. `MeasureCx` has no
  event, request or surface queues, so caching and skipping them is always
  correct.
- **I3:** After `Ui::layout()`, every node's `bounds/px/clip` equals the
  taffy output plus the scroll offsets, and no `STYLE/LAYOUT/PLACE` bit is
  set.
- **I4:** Damage covers every changed pixel. A moved node damages old ∪
  new. `Change::Paint` damages the node. Scrolling damages the viewport. A
  ready image damages its requesters. A theme epoch change damages
  everything.
- **I5:** Paint visits each `PaintEntry` once per frame and paints only
  inside `damage ∩ clip`. A steady-state paint makes **zero** heap
  allocations.
- **I6:** Shared edges stay shared. Sibling edges that are equal before
  snapping (within 1e-3 logical px) land on the same physical pixel at
  every scale.
- **I7:** Idle means asleep. With no damage, no `animating` node and no
  timer, the platform arms no timer, requests no frame callback and
  schedules no idle callback.
- **I8:** No I/O on the UI thread (§2 Errors).

### 3.3 Layout: adopt taffy 0.14 (decision)

**Taffy, not a rewrite of `layout.rs`.** Taffy implements CSS Flexbox
(including the freeze loop, `wrap` and baseline alignment) and CSS Grid
(tracks, `fr`, `minmax`, spans, overlapping items), with intrinsic sizing
through measure functions and a per-node constraint cache. Zed, Dioxus,
Bevy and Servo-derived Blitz use it. Its low-level API
(`LayoutPartialTree` + `CacheTree`, `compute_cached_layout`,
`compute_flexbox_layout`, `compute_grid_layout`, `compute_leaf_layout`)
runs **over Rot's own arena** with no second tree. 0.14 is already in the
local registry (MSRV 1.71, `arrayvec` and `smallvec` only). Use
`default-features = false, features = ["std","flexbox","grid","block_layout","content_size"]`.
Writing our own correct flex+grid with intrinsic sizing and caching would
be the same thing at a fifth of the maturity. Taffy's flexbox allocates
internally while it **computes**, so a frame that changes layout allocates.
A paint-only frame never runs taffy (budget §4).

**Translation** (one function, `style_of(&Layout, &Chrome, &Metrics, hidden, page)`):

| Rot `Layout` | taffy `Style` |
|---|---|
| `Arrange::Flex` + `Direction` | `Display::Flex`, `flex_direction` Row/Column; `direction: Rtl` from `Ui::set_rtl` |
| `Arrange::Grid{columns}` | `Display::Grid`, `grid_template_columns = repeat(n, minmax(0, 1fr))` (today's equal columns) |
| new `Layout::grid_cols(&[Track])`, `.span(n)` | explicit tracks (`Px`, `Fr`, `Auto`, `MinMax`), `grid_column: span n` (form layouts) |
| `Arrange::Overlay` + `anchor(x, y)` | `Display::Grid` with one cell; every child `grid_row = grid_column = 1`; `justify_self/align_self` from the anchor |
| `Arrange::Scroll` | Flex column, `overflow.y = Scroll`, `overflow.x = Hidden`, `scrollbar_width = metrics.scrollbar` (0 for overlay bars). The classic gutter is now **stable** (always reserved), as with CSS `scrollbar-gutter: stable`: no reflow when content starts to overflow. This is a deliberate behaviour change. |
| `gap`, `pad_x/pad_y` (`Space` resolved by metrics) | `gap`, `padding` (+ `Chrome.inset`) |
| `align`, `align_self`, `justify` | `align_items`, `align_self`, `justify_content`; new `Align::Baseline` → `AlignItems::Baseline` |
| `grow`, `shrink`, `width/height: Size::Px`, `min_*`, `max_*` | `flex_grow`, `flex_shrink`, `size`, `min_size` (**explicit `length(min)`, default 0, which keeps today's "may shrink to 0"**; documented deviation from CSS `auto`), `max_size` |
| new `.wrap()` | `flex_wrap: Wrap` |
| `set_hidden(true)`, non-current stack page | `Display::None` (replaces `shown_children` and `collapse`) |
| leaf with widget `measure` | `compute_leaf_layout` with Rot's measure: `known.width` → `Exact`, `Definite(w)` → `AtMost(w)`, `MinContent`, `MaxContent`; `Measured.baseline` → `LayoutOutput.first_baselines.y` |

**Passes**

1. **Sync:** only nodes with `STYLE` set: `style = style_of(...)`. A
   container with chrome recomputes `chrome()` first.
2. **Invalidate:** `LAYOUT` on a node clears its taffy cache and its
   ancestors' caches, stopping at the first ancestor already cleared.
3. **Compute:** `compute_root_layout(root, Definite(size))`. Clean
   subtrees answer from the cache. Text leaves answer `MinContent/MaxContent`
   from cached content widths, with no line breaking.
4. **Place:** walk the nodes whose `local` changed or that carry `PLACE`.
   Compute absolute logical edges `parent.x0 + local.x − scroll`, then
   `snap`, then `clip`, and damage old ∪ new where the box moved. Scrolling
   runs **only** this pass, on the scroll subtree.
5. **Order:** rebuild `order` if the structure, visibility, `eff_disabled`
   or clips changed. Each entry is a node or, after its subtree, a
   scrollbar.

`preferred_size(max_w)` and a new `min_content_width()` run the same
cached `compute_root_layout` with `AtMost`/`MaxContent`/`MinContent`.
Because the cache is keyed by input, the final layout is not disturbed.
`dialogs.rs:84-85` uses them instead of probing with width 1.

### 3.4 Frame pipeline

| Step | What happens | Cost when nothing changed |
|---|---|---|
| **Input** | wl events → `Ui::pointer_*`/`key`/`scroll`/`ime_input` → route (§1 row 8) → `Widget::input` → `Cx` sets `Change`, damage, `request_frame`, timers; app events queued | — |
| **Update** | `pump`: `App::event/message`; app calls `ui.update` → `Change::Paint` (damage node, `ACCESS`) or `Layout` (`LAYOUT`+`ACCESS`); `get_mut` = `Layout` | — |
| **Timers / animation** | the one calloop timer fires → `Ui::fire_timers(now)` → `Widget::timer`; frame callback → `Ui::frame(t)` → `Widget::frame` for `animating` nodes (a widget calls `request_frame` again to continue) | nothing armed |
| **Layout** | §3.3 passes 1–5, only if any `STYLE/LAYOUT/PLACE` bit is set; then the native (video) surfaces are placed | 0 |
| **Paint** | pick a free buffer; `region = buffer.stale`; one pass over `order`: per entry, per region rect hit, `set_clip(rect ∩ clip)` and paint; no allocation | not run without damage |
| **Commit** | `damage_buffer(new damage)`; `wl_surface.frame` if damage or animating; attach, commit | not run |
| **A11y** | if an AT is active and some `ACCESS` bit is set: an incremental `TreeUpdate` with the dirty nodes, the parents whose child lists changed, and focus | 0 |

**Input to photon:** the client commits within the same dispatch as the
input when no frame callback is pending. Otherwise it commits at the
callback, which rot-wm sends after its vblank-driven render. The path is
therefore input → commit (client work) → the compositor's next vblank.

### 3.5 Caches: keys and bounds (all on `rot_base::Lru`, all per `Env`)

| Cache | Key | Value | Bound | Invalidation |
|---|---|---|---|---|
| Glyph masks (`rot-text`) | `GlyphKey` (font id, glyph, size/64, x bucket of 4, AA mode, hinted, variation hash) | mask bytes | **4 MiB** | font generation |
| Shaped text (`rot-text` `TextCache`) | `(hash64(text), TextStyle::key(), width q1/64 or MAX, scale bits, elide)`, with the text stored to verify hits | `Rc<TextLayout>` | **2 MiB** (cost ≈ 512 + 48·len) | font generation; theme epoch via style key |
| Retained paragraphs (`rot-text` `Paragraph`, owned by a widget) | its own text/style/spans/scale | shaped layout + content widths + current line breaks | one per text widget | reshape on text/style/spans/scale; re-break on width only |
| Decoded images (`ImageStore`) | interned `IconName` (`"name"` or a fallback chain `"a;b;c"`, `Arc<str>`) + px, or an image id | `Loading{waiters}` / `Ready(Image)` / `Missing` | **16 MiB** | icon theme change (epoch) |
| Scaled images (`ImageStore`) | `(image id u64, w, h)` | `Image` at exact size | **8 MiB** | source evicted |
| Taffy constraint cache | taffy `LayoutInput` | `LayoutOutput` | 9 + 1 slots per node (fixed) | `LAYOUT` dirty on the node and its ancestors |
| shm buffers | per surface | ≤ 2 (3 only while the compositor holds two) | `pool_should_shrink` | resize |

**Text engine decisions** (doc comment in `rot-text/src/lib.rs`, C2):

- Stack: fontique with the Fontconfig backend for discovery and fallback
  per script, with the **locale set** (`StyleProperty::Locale` from
  `LANG`) so Han unification picks the JP/SC/TC face. The emoji generic
  family comes last.
- parley for shaping, bidi, segmentation and line breaking, with
  `complex-scripts` **on**: Thai, Lao, Khmer, Myanmar and CJK word breaks
  (closes `text-dictionary-breaks`).
- swash for raster.
- Glyphs are cached as **per-glyph masks** with no atlas. Rot composites on
  the CPU into shm, so an atlas texture buys nothing.
- Horizontal subpixel *positioning* uses 4 buckets. The vertical position
  snaps to the baseline pixel.
- Hinting applies at ≤ 24 physical px.
- Anti-aliasing is grayscale by default. LCD RGB/BGR only when the
  surface's output reports horizontal RGB/BGR subpixels, normal transform
  and scale 1 (C3 wires this per surface; closes `text-subpixel-config`).
- Rich text is `Span{weight, italic, color, size, family, underline,
  strikethrough, background}`. IME preedit is an underline span.
- Editing geometry (`hit`, `caret`, `selection_rects`, `move_caret`)
  stays parley's.

### 3.6 Images

`ImageStore` lives in `Env`. `cx.icon(name, px) -> Option<Image>` (an
`Arc` clone, no allocation) returns at once.

- **On a miss** it records the requesting node, then enqueues the job,
  deduplicated, on a bounded queue (256) to **one** loader thread
  `rot-ui-images`.
- **The loader** resolves the name through the installed resolver (the
  rot-desktop icon theme, fallback chains in order) and decodes PNG or
  SVG (resvg).
- **When decoding finishes** it delivers the result on a calloop channel.
  `Env` stores it and damages every waiting node in every `Ui` of the
  thread. Until then the widget paints its fallback (nothing, or its text
  initial).
- **Scaling:** `ImageStore::scaled(&Image, w, h)` resamples once per size.
  `Painter::image` blits exact-size images only.
- **Tests:** `ImageStore::set_sync(true)` makes the whole path synchronous.
- **The blocking `rot_ui::icon()`** stays public for worker threads only
  and is documented so.

## 4. Budgets and how each is checked cheaply

All counters live in `rot_base::stats`: thread-local `Cell<u64>`s, always
compiled in and one add each. `ROT_UI_STATS=1` prints any frame over budget
to stderr, plus a summary at exit with the `Env` cache bytes and
`VmRSS/RssAnon` read from `/proc/self/status`.

| Budget | Target | Check (no VM) |
|---|---|---|
| **Idle CPU** | 0 wakeups when nothing is dirty, animating or timed (app timers such as a clock tick are the only exception) | Unit test: after settle, `!ui.wants_frame() && ui.next_deadline().is_none()`. Platform test (headless calloop with a fake surface): dispatch for 200 ms, `stats::WAKEUPS == 0`. |
| **Allocations per steady-state frame** | **0** for paint-only frames (hover, focus, `Change::Paint`, caret move, full repaint) | `crates/rot-ui/tests/alloc.rs` with `rot_base::CountingAlloc` as `#[global_allocator]` over a 200-node UI (labels, buttons, checkboxes, icons, a 10k-row table, a scroll area, a text area). The extra test files from C7/C9 cover their widgets. Layout frames are bounded instead (taffy internals): ≤ 4 allocations per recomputed container, asserted. |
| **Work per change** | One label text change: 1 leaf measure, ≤ 1 shape, taffy only on its ancestors, damage = the label (plus siblings that moved). Scroll: 0 measures, 0 taffy calls. | `stats::MEASURE`, `SHAPE`, `LAYOUT_NODE`, `NODE_PAINT` asserted in C4/C6 tests |
| **Frame time** | Layout + paint for a one-widget change ≤ 1 ms. Full repaint of a 1920×1080 window ≤ 8 ms. Scroll of a 10k-row table ≤ 4 ms (x86_64 from 2018, release build) | `ROT_UI_STATS=1` reports `layout_us/paint_us` per frame over budget. Tests assert the work counts above (deterministic) rather than times. |
| **Input-to-photon** | Client: input event → `commit` ≤ 4 ms. End to end ≤ one refresh + 4 ms (≤ 21 ms at 60 Hz), with rot-wm rendering at the next vblank | `stats::INPUT_TO_COMMIT_US` (wl event time vs `CLOCK_MONOTONIC`, the compositor's clock); over-budget frames are logged |
| **Memory per app** | `Env` caches ≤ 30 MiB hard cap (4 + 2 + 16 + 8), typically < 8 MiB. One font collection and one glyph cache per process. shm ≤ 2 × w × h × 4 per surface. Monitor or Settings at 1280×800 idle: RssAnon ≤ 40 MiB. | Lru budget tests (C1, C2, C3). `stats::TEXT_SYSTEMS == 1` per thread (C3). The RSS figure comes from the `ROT_UI_STATS` exit line, one manual run per release, recorded in ARCHITECTURE Status. |

## 5. Work packages

**Rules for every builder:**

- Read §2 and §3 first, then `docs/ARCHITECTURE.md` (Conventions, Native
  platform).
- Refactor; do not patch. Delete what the new core does, and name in your
  report what bad code you replaced.
- Every package ends with the system **fully built**: `cargo check
  --workspace` passes, all apps compile, and no feature flag hides
  half-done work.
- At the end only, run `cargo test` and `cargo clippy` once for the crates
  you touched. No workspace test loops, no VM, no screenshots, no
  sub-agents.
- If the same failure repeats twice, stop and report.
- Every file you rewrite is converted to `get()`/iterators (no `[]`
  indexing outside tests).
- `docs/ARCHITECTURE.md` is edited only by C12. Gap rows a package closes
  are listed in its report.

**Lanes:** at most two parallel lanes, A and B. Inside a phase the two
packages touch disjoint files. Merge both before the next phase starts.

| Phase | Lane A | Lane B |
|---|---|---|
| 0 | **C1** rot-base (alone) | — |
| 1 | **C3** Env, theme, images | **C2** rot-text engine |
| 2 | **C4** layout engine (taffy) | **C5** one clock, one watcher |
| 3 | **C6** paint pipeline + incremental a11y | **C7** data views and composites |
| 4 | **C8** frame clock, timers, animation | **C9** controls |
| 5 | **C10** rot-shell on the core | **C11** Explorer, Launch, Clock adopt the core |
| 6 | **C12** Monitor, Software, Settings + close-out (alone) | — |

---

### C1: rot-base, the shared vocabulary crate

**Files:** `crates/rot-base/**` (new), root `Cargo.toml` (workspace dep),
`crates/rot-ui/{Cargo.toml,src/geom.rs}`,
`crates/rot-layout/{Cargo.toml,src/geom.rs}`,
`crates/rot-text/{Cargo.toml,src/cache.rs}`.

**Change:**
1. `rot_base::units`: `Bounds`, `PxRect` (moved from `rot-ui/src/geom.rs`),
   `px(v: f64, scale: f64) -> i32` (the one rounding rule), `snap`,
   `line_px`.
2. `rot_base::Damage`: the same merge semantics as today, stored as
   `[PxRect; 8]` + len (no heap); `iter()`, `take_into(&mut Damage)`.
3. `rot_base::Lru<K: Copy+Hash+Eq, V>`:
   - a slab of entries with `prev/next: u32` links and a `HashMap<K, u32>`;
   - `get` touches recency in O(1), `insert(k, v, cost)` evicts the least
     recently used until within the byte budget, `remove`, `stats()`.
4. `rot_base::stats`: thread-local named counters (`count(Stat::Shape)`,
   `snapshot()`, `reset()`). `rot_base::CountingAlloc` (feature
   `count-alloc`) is a global allocator wrapper that counts allocations
   per thread.
5. `rot-ui/src/geom.rs` re-exports these (the public paths
   `rot_ui::geom::*`, `rot_ui::{Bounds, PxRect}` stay the same).
   `rot-layout/src/geom.rs` `px`/`snap` call `rot_base::px` and keep its
   f64 origin+size types; the doc comment says why (compositor geometry).
6. `rot-text` `GlyphCache` runs on `Lru`, with cost = mask bytes + 64.
   `CacheStats` is unchanged. Delete the sort-all eviction
   (`cache.rs:165`).

**Acceptance:**
- Lru: 100k random operations never exceed the budget; recency order holds;
  `get` makes 0 allocations (counted).
- The `Damage` tests move to rot-base. `Damage` is `Copy`-sized and no
  operation allocates.
- Property test: for 10k random logical edges at scales
  {1, 1.25, 1.5, 1.75, 2, 2.5, 3}, `rot_ui` and `rot_layout` snapping give
  identical physical edges.
- `cargo test -p rot-base -p rot-text -p rot-layout -p rot-ui`;
  `cargo check --workspace`. rot-base uses `[lints] workspace = true`.

### C2: rot-text, the complete text engine (lane B, phase 1)

**Files:** `crates/rot-text/**` only.

**Change:**
1. **`Paragraph`** (retained, owned by a widget):
   - `new(text, &TextStyle)`; `set_text`, `set_style`, `set_spans`
     (each returns whether anything changed);
   - `content_widths(ts, scale) -> (min, max)`, logical, from parley
     `calculate_content_widths`, cached per shape;
   - `layout(ts, width: Option<f32>, scale) -> &TextLayout`: reshape only
     when text/style/spans/scale changed; re-break (`break_all_lines` and
     alignment again) only when the width changed;
   - `first_baseline()`.
2. **`TextSystem::layout_cached(text, &TextStyle, width, scale) -> Rc<TextLayout>`**
   on `Lru` with the §3.5 key and a **2 MiB** default. A hit makes no
   allocation (the text is compared against the stored copy).
   `TextStyle::key() -> u64` hashes every field without allocating.
3. **`layout_elided`** is reimplemented with **at most two shapes on a miss
   and none on a hit**:
   - shape the full text (cached), and return it if it fits;
   - otherwise walk the first line's clusters to the last boundary where
     `advance + ellipsis_width ≤ avail` (the ellipsis is shaped once per
     style, cached);
   - shape `prefix + "…"` once (cached).
4. **Spans:** add `size`, `family`, `underline`, `strikethrough` and
   `background`. `draw` paints backgrounds before glyphs, and underline and
   strikethrough from parley's decoration metrics. `Span::preedit(range)`
   is an underline.
5. **`TextSystem::set_locale(&str)`** pushes the default
   `StyleProperty::Locale`.
6. **Dictionary breaks:** turn on parley `complex-scripts` and delete
   `ROT-GAP(text-dictionary-breaks)`. Record the binary size delta of
   `rot-monitor` (release) in the report.
7. **Policy:** the decisions in §3.5 go into the `lib.rs` doc comment. The
   old `layout`/`layout_rich` API keeps its signatures (one-off,
   uncached).

**Acceptance (rot-text tests):**
- `Paragraph`:
  - setting the same text keeps `stats::SHAPE` unchanged;
  - a width change gives 0 shapes and 1 re-break;
  - for `"aa bbbb c"` at size s, min-content equals the width of `bbbb`
    and max-content equals the whole line.
- `layout_cached`:
  - a second identical call makes 0 allocations (`tests/alloc.rs` with
    `CountingAlloc`) and 0 shapes;
  - 10k distinct strings stay within the budget.
- Elision:
  - ≤ 2 shapes on a miss, 0 on a hit;
  - the width is ≤ avail and the result ends in `…`;
  - the cut never splits `é` or `👍🏽`.
- Underline and strikethrough paint rows of coverage under and through the
  glyphs (canvas pixel check).
- Thai `สวัสดีครับ` wrapped at a narrow width breaks only at dictionary word
  boundaries (checked on `lines()` ranges).
- `set_locale("ja")` vs `("zh-CN")` picks different faces for `直` when both
  are installed (the test is skipped when they are not).
- `cargo test -p rot-text`, clippy, `cargo check --workspace`.

### C3: Env, one theme, async images (lane A, phase 1)

**Files:** `crates/rot-ui/src/{env.rs (new), ui.rs (construction, theme,
text-system and resize parts only), theme.rs, image.rs, paint.rs,
widgets/icon.rs, dialog.rs, lib.rs}`,
`crates/rot-ui/src/wayland/{mod.rs, popups.rs, dialogs.rs, surface.rs,
win.rs}`.

**Change:**
1. **`Env`** (per thread, `Rc`, `Env::current()`):
   - fields `text: RefCell<TextSystem>`, `theme: RefCell<Theme>`,
     `epoch: Cell<u64>`, `app_style`, `images: RefCell<ImageStore>`;
   - `Ui` holds `Rc<Env>` and `seen_epoch`; at layout, an epoch change
     triggers `invalidate_all` and full damage;
   - `Ui::new(&tokens)` keeps its signature and sets the `Env` theme when
     the tokens differ; `set_tokens` and `set_app_style` write `Env` and
     bump the epoch;
   - `Ui::theme()` returns `Ref<Theme>` (deref-compatible for apps).
2. **Delete:** `Ui.text`, `Ui.theme`, `with_text_system`, `new_like`'s text
   parameter (`new_like()` keeps the look only), `into_text_system`,
   `adopt_theme`, `State.text_pool` and all TextSystem lending in popups
   and dialogs.
3. **Theme:**
   - precompute `role_styles: [TextStyle; TextRole::COUNT]`;
   - `text_style(&Look) -> &TextStyle` returns a borrow, not a clone;
   - `Look.face: Option<Arc<TextStyle>>`, so `Look` clones never allocate;
   - `LookOverride::font(TextStyle)` keeps its signature.
4. **`ImageStore`** per §3.6, replacing `image.rs`'s global `Mutex` cache:
   - interned names with fallback chains, a loader thread on a calloop
     channel installed by `wayland/mod.rs`, waiters damaged on delivery,
     and `scaled()`;
   - `PaintCx::icon(name, px)` and `PaintCx::scaled(&Image, w, h)`;
   - `widgets/icon.rs` paints a fallback until the image is ready;
   - `Painter::image` no longer resamples: a size mismatch is a debug
     assertion plus a nearest-pixel blit.
5. **Per-surface `RenderConfig`:** `Win` records its output's subpixel
   layout, transform and scale, and sets
   `env.text.set_render_config(...)` before painting (policy in §3.5).
   Delete `ROT-GAP(text-subpixel-config)`.

**Acceptance:**
- Two `Ui`s on one thread share one glyph cache: `stats::TEXT_SYSTEMS == 1`
  after opening a popup and a dialog headless.
- The first paint of an unseen icon returns without resolving or reading
  it (the test resolver records its thread id ≠ the UI thread). After the
  ready message, the node is damaged and paints the image.
- Painting a 16 px PNG at 24 px twice scales once (`stats::IMAGE_SCALE == 1`).
- Cloning a `Look` with a face override allocates 0.
- `set_tokens` on one `Ui` invalidates a second `Ui` on the thread at its
  next layout.
- `rg -n 'text_pool|into_text_system|with_text_system|adopt_theme|order\.remove\(0\)' crates/rot-ui/src`
  is empty.
- `cargo test -p rot-ui`, clippy, `cargo check --workspace`.

### C4: the layout engine on taffy (lane A, phase 2; needs C2 and C3)

**Files:** `crates/rot-ui/Cargo.toml` (taffy),
`crates/rot-ui/src/layout.rs`, `src/ui.rs` (split into
`src/ui/{mod.rs, tree.rs, layout.rs, input.rs, paint.rs, access.rs}`; paint
and access are moved verbatim), `src/widget.rs`, the `measure`/`inset`
methods of every widget (`src/widgets/*.rs`, `src/textarea/{mod,view}.rs`,
`src/file_dialog.rs`), `src/widgets/label.rs` (in full),
`src/wayland/{surface.rs, popups.rs, dialogs.rs}` (sizing calls), the
layout tests (`core_tests.rs`, `container_tests.rs`, `gap_tests.rs`,
`tests.rs`).

**Change:**
1. **taffy:** implement `TraversePartialTree`, `LayoutPartialTree`,
   `CacheTree`, `LayoutFlexboxContainer`, `LayoutGridContainer` and
   `LayoutBlockContainer` for the arena (`NodeId` = slot index; the
   generation is checked at the `Ui` API boundary).
2. **Translation:** the §3.3 table, the new builder items (`wrap`,
   `Align::Baseline`, `grid_cols`, `Track`, `span`) and the five passes.
3. **Widget contract:** the §3.2 `measure`/`chrome`/`MeasureCx`.
   - **Label** moves to `Paragraph` with true min/max-content and a
     baseline. It is the reference implementation.
   - **Non-wrapping controls** report min = max (correct, not a stub).
   - **Tabs, SidebarStack and Split** report their strip as `Chrome`
     (computed in `chrome()`, no allocation).
4. **Dirty model:**
   - `Change`, with `update` generic over `Into<Change>`; `get_mut` =
     `Change::Layout`;
   - `set_layout`/`set_hidden`/stack page/`set_look` → `STYLE`;
   - scrolling → `PLACE` only;
   - `ACCESS` set only where §3.4 says.
5. **Sizing:** `preferred_size` keeps its signature, and `min_content_width()`
   is added. `dialogs.rs:84-85` uses them.
6. **Delete:** `Ui::measure`, `Ui::arrange`, `shown_children`, `collapse`,
   and `layout::{flex, grid, overlay, flex_content, FlexItem}` (no app uses
   them).

**Acceptance:**
- **Ported tests:** existing layout tests pass at scale 1. The only
  expected differences are the stable scroll gutter, documented in each
  changed assertion.
- **Wrapping:** a row `[Label::wrap grow 1, Button]` at 200 px wraps the
  label, and the row's height equals the wrapped label's.
- **Baseline:** in a row with `Align::Baseline`, a `Label` and a `TextInput`
  have their first baselines on the same physical row (fixes ux-cohesion A,
  `label.rs:86-91`, at the root).
- **Grid:** `grid_cols([Px(200), Fr(1)])` gives a 200 px label column; the
  controls fill the rest.
- **Incremental layout:** in a 500-node tree, one `Label::set_text` gives
  `stats::MEASURE == 1` and `LAYOUT_NODE ≤ depth × max fanout`.
  `Change::Paint` gives 0 layout work. A wheel scroll gives 0 measures,
  0 taffy calls, and damage = the viewport.
- **Edges (I6):** 50 random nested flex rows at 1.25/1.5/1.75 leave no
  gap or overlap between siblings.
- `cargo test -p rot-ui`, clippy, `cargo check --workspace` (apps
  unchanged).

### C5: one clock, one watcher (lane B, phase 2)

**Files:** root `Cargo.toml` (workspace dep `jiff = "0.2"`),
`crates/rot-core/{Cargo.toml, src/locale.rs, src/fmt.rs, src/watch.rs
(new), src/lib.rs}`, `crates/rot-ui/src/watch.rs`,
`apps/rot-explorer/src/watch.rs`, `apps/rot-clock/{Cargo.toml,
src/moment.rs, src/recur.rs, src/state.rs}`.

**Change:**
1. **jiff is canonical** (§2 Time), with the system tzdb
   (`/usr/share/zoneinfo`) and `TZ`.
   - `rot_core::locale::CivilDate` becomes a newtype over
     `jiff::civil::Date`; its public methods keep their signatures and
     delegate, so the 117 call sites in rot-ui date widgets and apps do not
     change.
   - Add `From`/`Into` `jiff::civil::Date` and `Weekday` ↔
     `jiff::civil::Weekday`.
   - `CivilDate::today()` uses `jiff::Zoned::now()`.
   - `local_to_unix` and `at_unix` take a `&jiff::tz::TimeZone` and use
     jiff's DST disambiguation (`compatible`).
   - **Delete:** `fmt::local_offset` and its `libc::localtime_r`, and
     `civil_from_days`/`days_from_civil`; `fmt`'s date/time formatting is
     built on `jiff::Zoned`.
   - Add `rot_core::locale::language_tag() -> Option<String>` (BCP 47 from
     `LC_ALL`/`LC_CTYPE`/`LANG`, e.g. `ja-JP`), used by C6 for text fallback.
   - Add `rot_core::locale::strftime(&Zoned, pattern)` with the glibc
     conversions the shell's clock format uses (`%a %b %d %H %M %S %p %Y
     %m %e %j %u %V`, locale names). C10 then deletes the shell's libc
     `strftime`.
2. **rot-clock:** use `rot_core::locale` for presentation and jiff for
   everything else. `recur.rs` keeps its jiff recurrence (it already is
   the canonical math). `moment.rs` stops converting through `CivilDate`
   where a `Zoned` is at hand.
3. **One inotify implementation, `rot_core::watch`:**
   - `Watcher` (fd, `add(dir)`, `drain() -> names`, overflow flag) plus
     the `Batcher` moved from Explorer;
   - `rot-ui/src/watch.rs` keeps only the appearance policy
     (`relevant_name`, `appearance_dirs`) on top of it;
   - `apps/rot-explorer/src/watch.rs` keeps only its folder policy.

**Acceptance:**
- The existing `locale`, `fmt`, date widget and rot-clock tests pass
  unchanged.
- New: a DST-gap time (Europe/Berlin 2026-03-29 02:30) resolves like
  jiff's `compatible`; `strftime` matches glibc for the pattern list
  under `LANG=C` and `de_DE` (table test).
- `rg -n 'localtime_r|tm_gmtoff|fn civil_from_days|fn days_from_civil' crates apps/rot-clock`
  is empty.
- `rg -n 'inotify_init1' crates apps` shows only `rot-core/src/watch.rs`.
- `cargo test -p rot-core -p rot-clock -p rot-explorer -p rot-ui`,
  clippy, `cargo check --workspace`.

### C6: the paint pipeline and incremental accessibility (lane A, phase 3)

**Files:** `crates/rot-ui/src/ui/{mod.rs, paint.rs, access.rs, tree.rs}`,
`src/widget.rs` (`Cx`/`PaintCx` internals), `src/a11y.rs`, `src/paint.rs`,
`src/env.rs` (locale only),
`src/wayland/win.rs`, `crates/rot-ui/tests/alloc.rs` (new).

**Change:**
1. **Paint order:** maintain `order` with `eff_disabled` and clips; delete
   the ancestor walks.
2. **`Ui::paint(painter, region)`:**
   - a single pass, per §3.4; scrollbars are entries;
   - `Cx.repaint_rects` uses `Ui.scratch`;
   - no `Look` copies on the heap, no `Vec`.
3. **`Painter`:** convert pixel loops to `chunks_exact`/iterators (closing
   this file's indexing) and add an opaque fast path for `fill`.
4. **Accessibility:**
   - per-node `ACCESS`; hover and repaint no longer touch it;
   - `a11y.rs` sends incremental `TreeUpdate`s (dirty nodes, parents whose
     child list changed, focus), and the full tree only for
     `request_initial_tree`;
   - `access_tree()` stays as the test and initial-tree helper.
5. **Locale:** `Env` creation calls
   `text.set_locale(rot_core::locale::language_tag())` (C5), so script
   fallback follows the user's language.
6. **Stats:** per-frame stats (`NODE_PAINT`, `layout_us`, `paint_us`,
   `INPUT_TO_COMMIT_US`) and `ROT_UI_STATS=1` reporting (§4).

**Acceptance:**
- `tests/alloc.rs`, using the §4 scenario minus the widget kinds C7 and C9
  add: after warm-up, a full repaint, a hover change and a checkbox toggle
  (`Change::Paint`) with its layout and paint each make **0** allocations.
- A node outside every damage rect is not painted (`NODE_PAINT`).
- A node spanning two rects is painted once per rect, and the pixels equal
  a full repaint.
- Hovering a button produces no a11y update. Changing one label's text
  produces a `TreeUpdate` containing exactly that node.
- Pixel tests are unchanged. `cargo test -p rot-ui`, clippy,
  `cargo check --workspace`.

### C7: data views and composites on the core (lane B, phase 3)

**Files:** `crates/rot-ui/src/widgets/{table.rs, table_tests.rs, list.rs,
tree.rs, icon_grid.rs, chart.rs, date_grid.rs, date_edit.rs,
color_picker.rs, canvas.rs, image_view.rs, find.rs}`,
`src/textarea/**`, `src/file_dialog.rs`, `src/dialog.rs`, `src/popup.rs`,
`crates/rot-ui/tests/alloc_views.rs` (new).

**Change:**
1. **Cell text:** table, list, tree and icon-grid cells use
   `layout_cached`/`layout_elided`. Delete the per-widget `HashMap`s of
   layouts (`table.rs:551-552` and the like). Header and title text use
   `Paragraph`.
2. **Icons:** icon cells use `cx.icon`, which is async.
3. **Allocation-free paint:** virtualized rows paint without allocating.
   `date_grid` caches its cell metrics and the 1–31 and weekday layouts
   per epoch. `color_picker` keeps its planes as `Image`s that are rebuilt
   only when the hue or size changes. `image_view` and `canvas` use
   `scaled()`.
4. **TextArea:** keeps its viewport line cache (correct and bounded).
   Preedit is drawn as an underline span (C2). Its `measure` follows the
   C4 contract, with min-content 0 in wrap mode.
5. **Indexing:** the files above are converted.

**Acceptance:**
- `tests/alloc_views.rs`:
  - a 10k-row table repaint without scrolling makes 0 allocations;
  - a one-row scroll allocates only for the newly shown row's cache
    misses (≤ visible rows);
  - text area caret moves make 0 allocations.
- A 500-item icon grid's first paint resolves nothing on the UI thread.
- Existing table, date, colour, find and image-view tests pass.
- `cargo clippy -p rot-ui -- -W clippy::indexing_slicing` reports nothing
  in these files.
- `cargo check --workspace`.

### C8: frame clock, timers, animation (lane A, phase 4)

**Files:** `crates/rot-ui/src/widget.rs` (`Cx` API),
`src/ui/{mod.rs, input.rs, frame.rs (new)}`, `src/waker.rs`,
`src/wayland/{mod.rs, win.rs, popups.rs}`,
`src/widgets/{progress.rs, status.rs, tooltip.rs}`.

**Change:**
1. **Frames:** `Cx::request_frame()` and `Widget::frame(cx, FrameTime{now,
   dt})`. A `Ui` with `animating` nodes makes the platform request
   `wl_surface.frame` even without damage.
2. **Timers:** `Cx::set_timer(Duration) -> TimerId` and `cancel_timer`. The
   `Ui` keeps a heap and exposes `next_deadline()`. The platform keeps
   **one** calloop `Timer` re-armed to the minimum deadline over all
   `Ui`s, and `Ui::fire_timers(now)` delivers them.
3. **Motion:** animations use
   `tokens.motion.effective_duration_ms()`; 0 means they jump to the end
   and request no frames.
4. **Progress:** `Progress` and `StatusBar` indeterminate progress animate
   themselves, and only while the surface is visible (`Event::Visible`).
   Delete their `tick`/`set_phase`.
5. **Tooltips:** the delay becomes a `Ui` timer. Delete the special timer in
   `popups.rs`.
6. **App popups:** `Ui::open_popup(owner, PopupSpec)` can be called from
   `App::event/message`. This is the toolkit half of
   `shell-tray-menu-sync`.
7. **I7 test hook:** `State::armed_sources()`.

**Acceptance:**
- Indeterminate progress requests frames while visible, and none when
  hidden, determinate or under zero motion.
- A 50 ms timer fires exactly once at `now + 50 ms`; `next_deadline()` is
  then `None`.
- The tooltip tests pass on timers.
- Idle test (§4): a settled UI has `!wants_frame() && next_deadline() ==
  None`, and a headless loop shows 0 wakeups in 200 ms.
- `rg -n 'fn tick|fn set_phase' crates/rot-ui/src/widgets` is empty.
- `cargo test -p rot-ui`, clippy, `cargo check --workspace`.

### C9: controls on the core (lane B, phase 4)

**Files:** `crates/rot-ui/src/widgets/{button.rs, checkbox.rs, radio.rs,
switch.rs, combo.rs, slider.rs, spinbox.rs, text_input.rs, search.rs,
separator.rs, meter.rs, icon.rs, toolbar.rs, breadcrumbs.rs, menu.rs,
scrollbar.rs, stack.rs, tabs.rs, split.rs, mod.rs}`,
`crates/rot-ui/tests/alloc_controls.rs` (new).

**Change:**
1. **Text:** each control holds `Paragraph`s for its fixed text (labels,
   titles, menu items) and uses `layout_cached` for values that change
   (spin box, slider and combo values: the per-paint `String`s such as
   `combo.rs:248`, `slider.rs:145` and `spinbox.rs:151-168` go).
2. **Baselines:** text controls report the baseline of their text inside
   their frame, so form rows align on `Align::Baseline`.
3. **Delete** `widgets::TextCache` and every `to_string`/`format!`/`collect`
   on paint paths.
4. **Indexing:** the files above are converted.

**Acceptance:**
- `tests/alloc_controls.rs`: every control type repaints with 0
  allocations, and a slider drag (value change) runs layout and paint with
  0 allocations.
- A row of `Label`, `Button`, `TextInput`, `ComboBox` and `SpinBox` with
  `Align::Baseline` shares one physical baseline.
- `rg -n 'TextCache' crates/rot-ui/src` is empty.
- Indexing clippy is clean in these files.
- `cargo test -p rot-ui`, `cargo check --workspace`.

### C10: rot-shell on the core (lane A, phase 5; supersedes ux-cohesion WP10)

**Files:** `apps/rot-shell/**`.

**Change:**
1. **Bar:** the bar is a per-output `Ui` whose root is a row with left,
   center and right groups. Segments are toolkit widgets:
   - tags: flat `Button`s with `Tone` plus a selected look (selection
     colours);
   - title and clock: `Label`s; the clock is updated by an app timer aligned
     to the minute (or second), formatted with `rot_core::locale::strftime`
     (C5);
   - battery, volume, network: `Label`s;
   - tray: `Icon` widgets.
2. **Delete the private toolkit:** `paint_bar`, `paint_notes`,
   `layout_notes`, `modules::layout`, `blit`, `Model.text`
   (`TextSystem::new`, `shell.rs:180`), the theme copy, `icons.rs`'s
   loader and `fit`, the shell's `Tone`, `BarView`/`NotesView` custom
   paint, hit lists, and the libc `localtime_r`/`strftime`.
3. **Tray icons:** names go through `ImageStore` (SVG now works: delete
   `ROT-GAP(shell-tray-svg-icons)`). SNI pixmaps go through
   `Image::from_rgba`. Menus open with `Ui::open_popup` when `AboutToShow`
   answers: delete the menu half of `shell-tray-menu-sync`, and keep a row
   only for tooltip anchoring and scroll forwarding if they remain.
4. **Notifications:** a column of cards. Each card is a container with a
   1 px `separator` frame (`urgent` when critical; no accent), a
   `TextRole::Strong` summary, the app name and time as `Caption` muted, a
   `Body` text and action `Button`s. Notifications are stored as
   `Rc<Notification>` (no clones per layout).
5. **Calendar:** the popup is rot-ui's `DateGrid` in a `WidgetPopup`.
   Delete `calendar.rs`'s `Grid`.
6. **The rest of WP10:**
   - border widths are `metrics.border`/`line_px`, and card insets are
     `md`/`sm` (no `1.0`/`2.0` literals);
   - argument errors go through the shared CLI helper (ux WP3);
   - `update` replaces `get_mut`.
7. **Indexing:** convert, and remove the crate's lint table.

**Acceptance:**
- A clock change re-measures exactly one `Label`, reshapes at most once
  (`stats`), and damages only that label's rect on each output.
- A tray pixmap icon causes no file I/O.
- `rg -n 'fn blit|fn load_png|fn paint_bar|fn paint_notes|TextSystem::new|pub enum Tone|700\.0|localtime_r|strftime\(' apps/rot-shell/src`
  is empty (the only allowed `strftime` is a call to `rot_core::locale`).
- `cargo test -p rot-shell`, clippy with `[lints] workspace = true`,
  `cargo check --workspace`.

### C11: Explorer, Launch, Clock adopt the core (lane B, phase 5)

**Files:** `apps/rot-explorer/**`, `apps/rot-launch/**`, `apps/rot-clock/**`.

**Change:**
1. **Resolver:** each `main` installs
   `rot_ui::set_icon_resolver(rot_desktop::icons::lookup…)` (Clock gains
   one).
2. **Explorer, icons:** delete the per-row `mime_icon` lookup
   (`model.rs:371-380`). Rows carry an interned fallback chain built from
   `mime_icon_names(mime)`, cached per MIME type, not per row.
3. **Explorer, I/O:** UI-thread I/O audit. `std::fs::metadata` at
   `app.rs:1773` and the `symlink_metadata` loops at `:1434` and `:1470`
   move to `spawn_job`. A local config read at startup gets the comment
   `// ui-thread-io: local config`.
4. **`update`:** `ui.get_mut(x).map(|w| w.set_…())` becomes `ui.update`
   wherever the setter reports a change.
5. **Launch:** `preferred_size` stays. The bench path (`main.rs:449-456`)
   reports `ROT_UI_STATS` counters.
6. **Indexing:** convert the indexing in all three crates and remove their
   lint tables.

**Acceptance:**
- An Explorer test with a 2,000-entry folder model: the first table paint
  calls the resolver 0 times on the UI thread.
- `rg -n 'mime_icon\(' apps/rot-explorer/src` is empty.
- `cargo test`/clippy for the three crates (workspace lints),
  `cargo check --workspace`.

### C12: Monitor, Software, Settings adopt the core, then close-out (alone, phase 6)

**Files:** `apps/rot-monitor/**`, `apps/rot-software/**`,
`apps/rot-settings/**`, `crates/rot-ui/Cargo.toml`, `docs/ARCHITECTURE.md`,
`docs/plans/core.md` (status lines).

**Change:**
1. **Apps:**
   - icon resolvers installed;
   - `get_mut` → `update` where setters report changes;
   - Monitor keeps `get_mut_quiet` + `damage_bounds` (row damage is
     legitimate);
   - the Settings form pages use `Layout::grid_cols([Px(form_label_w),
     Fr(1)])` with `Align::Baseline` instead of hand-sized rows;
   - Monitor and Software progress use the self-animating `Progress`;
   - UI-thread I/O audit as in C11;
   - indexing converted and lint tables removed.
2. **rot-ui:** `[lints] workspace = true`. Delete the
   `ROT-GAP(indexing-lint)` marker. Its Gaps row keeps only rot-install
   (TUI), if anything is still open there.
3. **`docs/ARCHITECTURE.md`:**
   - *Native platform* describes the core (§3, in short): `Env`, taffy,
     the caches and their bounds, the frame pipeline, the budgets and
     their checks;
   - *Status* records the `ROT_UI_STATS` RSS figure for Monitor and
     Settings;
   - *Gaps*: delete the rows the packages closed; `ui-accessibility` drops
     "full-tree updates".

**Acceptance:**
- `cargo test -p rot-monitor -p rot-software -p rot-settings -p rot-ui`
  with workspace lints.
- `cargo clippy --workspace`.
- `ci/rot-dev.py check-gaps` passes.
- `rg -n 'ROT-GAP\(indexing-lint\)' crates apps` lists only rot-install,
  or nothing.

## 6. Ordering with the other plans

- **ux-cohesion:**
  - Batch 1 (WP1, WP3) and the compositor part of WP11 have landed.
  - **WP2 and WP10 are superseded here** (WP2 → C1, C3, C4, C6; WP10 →
    C10).
  - Run C1–C9, then ux **Batch 2** (WP4–WP6: metrics and feedback
    widgets on the new controls), then C10–C12, then ux **Batch 3**
    (WP7–WP9) and the rest of WP11.
  - ux WP4 can drop its per-paint `String` items (C9 removes them).
  - ux WP6's label-baseline item is solved by `Align::Baseline` (C4, C9).
- **New apps** (`docs/plans/README.md`) start after C9, so they are built
  on `Paragraph`, `cx.icon`, timers and `grid_cols` from day one.
