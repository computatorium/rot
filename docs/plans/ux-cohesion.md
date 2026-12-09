# UX cohesion: audit and work packages

Audit date: 2026-12-09, branch `arch-foundation` at `d8fcd0f`, done statically
(no VM, no screenshots). The rules are in `docs/DESIGN.md`. Every package below
removes a divergence at its source, so the fix is a token, a toolkit API or
deleted duplicate code. A per-site patch is not a fix.

## How to run this plan

> **Order with `docs/plans/core.md`:** core C1–C9, then Batch 2, then core
> C10–C12, then Batch 3 and the rest of WP11. WP2 and WP10 are superseded.

- **Four batches, run in order.** The packages inside a batch touch
  disjoint files and run in parallel, with at most 3 builders. Merge the
  whole batch before starting the next one: apps inherit the token and
  toolkit work.
- **Brief for every builder:** read `docs/DESIGN.md` and
  `docs/ARCHITECTURE.md` (Conventions, Native platform). Refactor; do not
  patch. Delete what a toolkit API now does. Do not spawn sub-agents. Run
  `cargo test -p <crate>` and `cargo clippy -p <crate>` once at the end for
  the crates you touched. Do not run workspace-wide test loops (rot-settings
  and rot-explorer do not compile until WP7 and WP8). No VM, no screenshots.
- A package is done when its acceptance criteria hold and `rg` finds none
  of the literals it lists in the files it owns.
- `docs/ARCHITECTURE.md` is edited only by the package that lists it, which
  is at most one per batch. The integrator updates the Status rows when a
  batch merges.

| Batch | Parallel packages | Theme |
|---|---|---|
| 1 | WP1 tokens and metrics · ~~WP2~~ (superseded by `core.md`) · WP3 CLI conventions | foundations |
| 2 | WP4 controls adopt metrics · WP5 data views, dialogs · WP6 new feedback/form widgets | toolkit |
| 3 | WP7 Settings · WP8 Explorer · WP9 Monitor + Software + Launcher | apps |
| 4 | ~~WP10~~ (superseded by `core.md` C10) · WP11 compositor + `rot theme` loader | session |

---

## Audit findings

The findings are grouped by kind. **[WPn]** names the package that removes
each one.

### A. Token gaps and hardcoded values in the toolkit

| Where | Finding | WP |
|---|---|---|
| `crates/rot-theme/src/tokens.rs:93` | `radius: 2` contradicted the rectangular look, and templates hardcode `radius=0`. **Fixed in this commit** (`radius: 0`). The templates should read `@radius@`. | WP1 |
| `crates/rot-theme/src/tokens.rs` | The UI had no type scale: one size for everything, with 700 weights hardcoded in apps. **Added in this commit:** `TextRole`, `Typography::size/weight` and `WEIGHT_REGULAR/STRONG`. No consumer uses them yet. | WP1, WP4–WP10 |
| `crates/rot-ui/src/theme.rs:22-52` | `Metrics` lacks `xxl` and every derived size (bar, mark, header, toolbar, sidebar, form columns, dialog widths and icons; DESIGN §2). | WP1 |
| `crates/rot-ui/src/layout.rs:15-37` | `Space` has no `Xxl`. | WP1 |
| `crates/rot-ui/src/theme.rs:250,266,274,281,298,321` | Hover/press mixes are literals: 0.06 four times, 0.12 for the scrollbar and **0.08** for the toolbar (inconsistent). | WP1 |
| `crates/rot-ui/src/theme.rs:95-123` | `Look` carries `font`, `size: Option<f32>` and `weight: f32`, not a `TextRole`, so apps pass raw sizes and weights. | WP1 |
| `crates/rot-ui/src/widget.rs:611-615` | Disabled sets `fg = muted`, the same colour as secondary text. DESIGN §5 says `unfocused`. | WP1 |
| `crates/rot-theme/tests/themes.rs:91-95` | State colours are used as text (`Tone::Urgent` …), but the test requires only 3:1 against the background, and does not check them on `surface`. | WP1 |
| `crates/rot-ui/src/widgets/progress.rs:157`, `meter.rs:143,165`, `chart.rs:177`, `status.rs:232`, `slider.rs:139` | Six copies of `control_h * 0.6` for bar heights. | WP4 |
| `crates/rot-ui/src/widgets/checkbox.rs:50`, `menu.rs:554` | Two copies of `control_h * 0.55` for the indicator. | WP4 |
| `crates/rot-ui/src/widgets/checkbox.rs:77-79`, `menu.rs:653-655` | The check-mark path is duplicated. | WP4 |
| `crates/rot-ui/src/widgets/menu.rs:1172` | The context-menu keyboard fallback is placed at a literal `+ 8.0`. | WP4 |
| `crates/rot-ui/src/widgets/combo.rs:253`, `spinbox.rs:184,221` | Arrow and button widths are ad-hoc fractions (`0.5`, `0.7`, `0.22`) of `control_h`. | WP4 |
| `crates/rot-ui/src/widgets/search.rs:81` | The size of the × glyph is `0.3 × h`, a separate fraction. | WP4 |
| `crates/rot-ui/src/widgets/list.rs:276`, `table.rs:1612` | Row icon size is `row_h - 4.0`. | WP5 |
| `crates/rot-ui/src/widgets/icon_grid.rs:60,338,600` | `icon_size: 48.0` and a guessed line height `ui_size_px * 1.4`. | WP5 |
| `crates/rot-ui/src/widgets/table.rs:1640`, `apps/rot-shell/src/shell.rs:98,554`, `apps/rot-settings/src/app.rs:827` | Bold is weight 700 (three places). DESIGN says `TextRole::Strong`, 600. | WP5, core C10, WP7 |
| `crates/rot-ui/src/widgets/stack.rs:276,380` | `SidebarStack` and `Tabs` inset text by `max(pad_x, md)` (12), but `List` and `Table` rows use `pad_x = sm` (8). Sidebars in different apps therefore have different left edges. | WP5 |
| `crates/rot-ui/src/dialog.rs:180`, `standard.rs:140`, `apps/rot-explorer/src/dialogs.rs:78,137,162` | Dialog widths are 420, 560, 560, 680 and 620, all literals. | WP5, WP8 |
| `crates/rot-ui/src/dialog.rs:343-380` | The primary button is not distinguished. There is no destructive role, so focus starts on the primary even for "Delete permanently". | WP5 |
| `crates/rot-ui/src/widgets/label.rs:86-91` | A label next to a control is only as tall as its text, so its baseline sits about 5 px above the control's (Settings form rows). | WP6 |
| `crates/rot-ui/src/widgets/mod.rs:19-20` | `ROT-GAP(ui-feedback)`: there is no empty/error/loading placeholder and no inline banner, so each app improvises (see C). | WP6 |

### B. Render- and input-path costs

| Where | Finding | WP |
|---|---|---|
| `crates/rot-ui/src/ui.rs:1159` | `n.children.clone()` allocates a `Vec` for **every node on every paint**. | core C6 |
| `crates/rot-ui/src/image.rs:197-213`, `widgets/icon.rs:89` | The first paint of each icon resolves the theme path and decodes PNG/SVG **synchronously inside `paint`** (blocking I/O on the UI thread: launcher, Explorer places, toolbar). | core C3 |
| `crates/rot-ui/src/image.rs:170-178` | The icon cache allocates `name.to_string()` per lookup, and eviction is `order.remove(0)`, which is O(n) on a 512-entry `Vec`. | core C1, C3 |
| `crates/rot-ui/src/paint.rs:206-243` | Images whose size differs from the destination are bilinear-resampled again **on every paint** (PNG icons, the 48 px grid). | core C3 |
| `crates/rot-ui/src/ui.rs:330-352` | Every `update`/`get_mut` sets `needs_layout` and re-measures the **whole tree**. Apps that use `get_mut` (Settings 25 sites, Explorer 27, shell 7) relayout even when nothing changed. | core C4 (relayout scope), C10–C12 (`update`) |
| `crates/rot-ui/src/widgets/combo.rs:248`, `slider.rs:230`, `spinbox.rs:238` | A `String` is allocated per paint to compare against the cached layout. | WP4 |
| `apps/rot-shell/src/shell.rs:341-456` | `paint_bar` reshapes **every segment twice per paint** (the `measure` closure at 372-378 and the layout at 430), with no cache. A clock tick reshapes the whole bar on every output. It also clears and fills the full bar (361-362) and allocates `hits`. | core C10 |
| `apps/rot-shell/src/shell.rs:154-177` | Tray icons are drawn pixel by pixel through `Painter::fill` (one call per pixel, each with a clip intersection). | core C10 |
| `apps/rot-shell/src/shell.rs:463,541` | Every layout and paint of the notifications clones all visible `Notification`s (summaries, bodies, actions). | core C10 |
| `apps/rot-shell/src/calendar.rs:147-185` | `Grid::cell` shapes "00" and "Ag" on every measure and paint, and the paint shapes about 49 strings each time. | core C10 |
| `apps/rot-explorer/src/app.rs:1685` | `std::fs::metadata` on the selected path runs on the UI thread. A stale network mount freezes the window. | WP8 |

### C. Ad-hoc widgets and duplicated chrome

| Where | Finding | WP |
|---|---|---|
| `apps/rot-settings/src/app.rs:41-56,375-379,1237` | `ClipSink` is an invisible widget used to copy. `Ui::set_clipboard` (`ui.rs:704`) now does this. | WP7 |
| `apps/rot-explorer/src/widgets.rs:1-130`, `app.rs:638-643,1321,1340,2257` | `Host` (clipboard, paste and context menu through a hidden widget) and `Mirror` (copies dialog text into an `Arc<Mutex<String>>`) are obsolete. Use `Ui::set_clipboard`, `Ui::paste_as` (`ui.rs:717`), `Ui::open_menu_at` (`ui.rs:679`) and `DialogSpec::text_field` + `DialogResult`. | WP8 |
| `apps/rot-settings/src/password.rs:22-60` | `SecretField` mirrors a password into shared state. Use `DialogSpec::password_field` (`dialog.rs:232`) + `DialogResult::take_text`. | WP7 |
| `apps/rot-settings/src/app.rs:324-336`, `apps/rot-explorer/src/app.rs:497-557` | Both build menu bars by hand instead of `standard_menu_bar`, so they have no Close, Preferences or Help item and their order differs from Monitor and Software. | WP7, WP8 |
| `apps/rot-settings/src/app.rs:343-354` | The sidebar is a hand-made `List` in a 200 px padded column, not `SidebarStack` (the toolkit was built for Settings). | WP7 |
| `apps/rot-settings/src/app.rs:361-366`, `apps/rot-explorer/src/app.rs:623-637` | Status uses ad-hoc `Label` rows instead of `StatusBar`. The search box is a `TextInput`, not a `SearchField`. | WP7, WP8 |
| `apps/rot-explorer/src/app.rs:562-575` | The toolbar is a row of plain `Button`s ("Back", "Forward", "Up") instead of `Toolbar`. | WP8 |
| `apps/rot-explorer/src/app.rs:796-823` | Breadcrumbs are rebuilt from `Button`s and "/" labels on every navigation, instead of `rot_ui::Breadcrumbs`. | WP8 |
| `apps/rot-monitor/src/app.rs:249-267`, `apps/rot-software/src/app.rs:149-166` | `bar()` and `page()` helpers are copied between apps. | WP6 → WP9 |
| `apps/rot-software/src/app.rs:97-107`, `apps/rot-explorer/src/dialogs.rs:150-160`, `apps/rot-settings/src/app.rs:886-897` | Key/value facts are shown three ways: a 2-column `Table`, a grid of labels and fixed-width label rows. | WP6 → WP7–WP9 |
| `apps/rot-settings/src/app.rs:808-818`, `apps/rot-monitor/src/app.rs:427`, `apps/rot-software/src/app.rs:390` | Empty, loading and hint states are bare muted labels. | WP6 → WP7, WP9 |
| `apps/rot-shell/src/icons.rs:23-140`, `shell.rs:154-177` | The shell has its own `Image`, PNG loader, `fit` and `blit`, duplicating `rot_ui::Image`, `Image::load`, `Painter::image` and `rot_ui::image::icon`. | core C10 |
| `apps/rot-shell/src/modules.rs:8-16`, `shell.rs:140-150` | The shell has its own `Tone` enum parallel to `rot_ui::Tone` (`Critical` ≡ `Urgent`; `Inverted` is the selection). | core C10 |
| `apps/rot-shell/src/shell.rs:600-660` | Notification action buttons are painted by hand (fill, frame, centred text) instead of reusing the button look and `control_frame`. | core C10 |
| `apps/rot-shell/src/calendar.rs:140-210` | The month grid is an app-local date widget. It is the seed of `ROT-GAP(ui-inputs)` date picker. Keep it local but cached (WP10), and record it as the reference for the gap. | core C10 |
| `apps/rot-wm/src/theme.rs:117-160`, `crates/rot-ui/src/theme.rs:386-428`, `apps/rot/src/theme.rs:43-71`, `apps/rot/src/sys.rs:16`, `apps/rot-settings/src/store.rs:189` | The appearance loader (`data_dir`, `appearance_check`, `find_palette`, `resolve_auto(.., true, ..)`) exists **four times**. This breaks ARCHITECTURE principle 5. | WP1 (one implementation) → WP7, WP11 |

### D. Colour-role violations

| Where | Finding | WP |
|---|---|---|
| `apps/rot-shell/src/shell.rs:576-582` | Every notification card has an **accent** border, but the accent marks focus only. Normal cards should use `separator`; critical ones keep `urgent`. | core C10 |
| `apps/rot-wm/src/theme.rs:62-69` | The wm recomputes `text_on_focused` instead of using the `accent_text` token, which rot-theme derives with a 4.5:1 guarantee. | WP11 |
| `apps/rot-explorer/src/app.rs:172,201-203` (`DirModel { muted, urgent }`) | Table cells store resolved `Rgba`s, which go stale on a live theme change. Use `Cell::tone(Tone::Muted/Urgent)`. | WP8 |
| `apps/rot-settings/src/pages/appearance.rs:16` | The "Cherry blossom" accent preset is `#e6a1b4`. The palette accent is `#d8a0b4`, so the default and the preset with its name differ. | WP7 |
| `apps/rot-install/src/tui/mod.rs:224` | Installer errors are drawn in the **accent** colour. They should be bold, with an `error:` prefix (and red only where colour is allowed). | WP3 |
| `apps/rot-install/src/tui/widgets.rs:13` | `Color::Indexed(175)` on the Linux console (which has no 256-colour palette and whose Rot palette is a grey ramp). | WP3 |

### E. Spacing, alignment, size divergences

| Where | Finding | WP |
|---|---|---|
| `apps/rot-monitor/src/app.rs:326`, `apps/rot-software/src/app.rs:314`, `apps/rot-explorer/src/app.rs:591`, `apps/rot-settings/src/app.rs:347` | Four sidebar widths: 130, 130, 190 and 200. | WP7–WP9 |
| `apps/rot-settings/src/app.rs:359,370` vs `apps/rot-monitor/src/app.rs:261-267`, `apps/rot-software/src/app.rs:161-166` | Content padding is `md` + `sm` (Settings) against `sm` (Monitor, Software). | WP6 → WP7, WP9 |
| `apps/rot-settings/src/app.rs:34-36` | `CONTROL_W = 300` and `KEY_W = 200` are app constants that should be metrics. | WP1 → WP7 |
| `apps/rot-settings/src/app.rs:886-930` | In form rows the label is top-aligned at text height while the control is `control_h`, so the baselines are misaligned. | WP6 → WP7 |
| `apps/rot-monitor/src/app.rs:506,899,910`, `apps/rot-explorer/src/dialogs.rs:157` | Fixed widths 180, 160, 170 and 420 are layout widths, not content measures. | WP8, WP9 |
| `apps/rot-shell/src/shell.rs:244,493,519,526,534,590-591` | Literal `1.0` / `2.0` stand for the 1 px border in logical units, which is wrong at fractional scales. Use `metrics.border` / `line_px`. | core C10 |
| `apps/rot-wm/data/wm.toml:15-16` | `gaps_inner = 3`, `gaps_outer = 3` are off the 4 px grid. | WP11 |
| `apps/rot-wm/src/titles.rs:21` | Title inset `PAD = 6.0` is off-grid and not a token. | WP11 |
| `crates/rot-layout/src/tree.rs:135` | The tab/stack `header_height` is a fixed 20 and does not follow density. | WP11 |

### F. Wording and keys

| Where | Finding | WP |
|---|---|---|
| `apps/rot-explorer/src/app.rs:502-552` | Menus use Title Case ("New &Folder", "Open &Terminal Here", "Select &All", "Delete &Permanently…"), while Monitor, Software and the standard bar use sentence case ("Select &all"). | WP8 |
| `apps/rot-explorer/src/dialogs.rs:138,163` | "Close" is `ButtonRole::Primary`. The standard (`standard.rs:142,153`) makes it `Cancel`. | WP8 |
| `apps/rot-settings/src/app.rs:377-386` | Chords are hardcoded (not rebindable through `[keys]` and `bind_keys`), the ids are kebab-case (`prev-category`), and the **Alt+Down conflict** steals ComboBox's open key (`combo.rs:135`). `SidebarStack` already offers Ctrl+PageUp/PageDown. | WP7 |
| `apps/rot-settings/src/pages/defaults.rs:34` | "Could not read …" where every other message says "Cannot …". | WP7 |
| `apps/rot/src/ui.rs:83`, `apps/rot/src/doctor.rs:155`, `apps/rot/src/snapshot.rs:185`, `apps/rot-install/src/main.rs:170`, `apps/rot-install/src/maintain.rs:53`, `apps/rot-install/src/engine.rs:463` | Four different dry-run endings. | WP3 |

### G. CLI divergences

| Where | Finding | WP |
|---|---|---|
| `apps/rot-install/src/main.rs:63-68` | Every error exits 1. There is no usage/diagnosed class 2 (DESIGN §15). | WP3 |
| `apps/rot-install/src/main.rs:37-38` | `--yes` has no `-y` (`rot` has one). | WP3 |
| `apps/rot-install/src/main.rs:242-310` | `--list-disks` has no `--json`, although its output is machine-relevant (stable ids, targets). | WP3 |
| `crates/rot-storage/src/units.rs:8-42`, used at `apps/rot-install/src/main.rs:19` | A second byte formatter beside `rot_core::fmt::bytes`, and the output differs: `476.0 GiB` vs `476 GiB`, with the 1023.95 carry missing. | WP11 |
| `apps/rot-install/src/main.rs:146-151`, `maintain.rs:49-53` vs `apps/rot/src/ui.rs:72-76` | Two step-preview formats (`== phase` + numbered vs `  what  argv`). | WP3 |
| `apps/rot/src/doctor.rs:18-35` | The severity tags are `[ ok ]`, `[ warn ]`, `[ERROR ]`: mixed case and bracketed padding. | WP3 |
| `apps/rot/src/boot.rs:36,89`, `theme.rs:148,164`, `snapshot.rs:97,106`, `pkg.rs:199,226,322,391`, `sys.rs:118-120,271`, `ui.rs:74` | Eleven hand-padded tables with fixed widths (10, 12, 22, 24, 32, 36, 44 …). Long values break alignment, there are no headers except in snapshots, and there is no TTY elision. | WP3 |
| `apps/rot-wm/src/main.rs:107-110` | `rot-wm check-config` on an invalid file exits 1. It should exit 2 (diagnosed), like `rot` does for `config::Invalid`. | WP3 |
| `apps/rot-monitor/src/main.rs:41`, `rot-software/src/main.rs:42`, `rot-explorer/src/main.rs:49`, `rot-settings/src/main.rs:42`, `rot-shell/src/main.rs:79`, `rot-launch/src/main.rs:76` | Six hand-rolled argument loops, each of which dumps the whole usage text on error. | WP7–WP9, core C10 (one shared helper from WP6) |
| `ci/rot-dev.py:504,515,522` (and other progress `print`s) | Progress goes to stdout. DESIGN puts results on stdout and progress on stderr. | WP3 |

---

## Batch 1: foundations (3 builders in parallel)

### WP1: Tokens, metrics and one appearance loader

**Files (exclusive):** `crates/rot-theme/src/{tokens.rs,lib.rs,render.rs}`,
`crates/rot-theme/tests/themes.rs`, `themes/templates/**`,
`crates/rot-core/{Cargo.toml,src/lib.rs,src/appearance.rs (new)}`,
`crates/rot-ui/src/{theme.rs,layout.rs,widget.rs,watch.rs,lib.rs}` (`lib.rs`:
re-exports only), `crates/rot-ui/src/tests.rs` (theme/metrics tests only),
`docs/ARCHITECTURE.md`.

**Change:**
1. `rot_ui::Metrics` gains `xxl, bar_h, mark, header_h, toolbar_h, sidebar_w,
   form_label_w, form_control_w, dialog_narrow, dialog_normal, dialog_wide,
   icon_sm, icon_md, icon_lg, icon_xl` and `fn row_icon()`. Compute them in
   `Metrics::from_tokens` exactly as in DESIGN §2. Add `Space::Xxl`.
2. `pub const HOVER_MIX: f32 = 0.06; pub const PRESS_MIX: f32 = 0.12;` in
   `rot_ui::theme`. Replace every literal mix in `Theme::from_tokens`. The
   toolbar's 0.08 becomes `HOVER_MIX`.
3. `Look`: replace `font: FontRole`, `size: Option<f32>` and `weight: f32` with
   `text: TextRole`. `Theme::text_style(look)` takes size and weight from
   `Typography::size/weight` (Mono picks the mono family).
   `LookOverride { text: Option<TextRole> }` replaces `font/size/weight`.
   Delete `FontRole` (its only users are `theme.rs` and the `lib.rs`
   re-export) and re-export `TextRole`. The only app user,
   `rot-settings/src/app.rs:827`, does not compile anyway and is rewritten
   in WP7.
4. `PaintCx::look` (`widget.rs:611`): disabled `fg = unfocused`, and `muted`
   stays `muted`.
5. `crates/rot-core/src/appearance.rs`: `BUILTIN_PALETTE` (`include_str!` of
   `themes/palettes/rot.toml`), `builtin_tokens()`, `data_dir()`,
   `appearance_check()`, `find_palette(id)`, `load_tokens() -> Result<Tokens>`
   and `load_tokens_or_builtin()`, moved from `rot-ui/src/theme.rs`.
   `rot-core` gains a dependency on `rot-theme` (both headless; record it in
   the ARCHITECTURE workspace table). `rot_ui::theme::{load_tokens,
   load_tokens_or_builtin}` become one-line wrappers or re-exports. The wm
   and the `rot` CLI switch to it in WP11, and Settings in WP7.
6. Tests in `themes.rs`: state colours ≥ 4.5 (`rot`) / ≥ 7 (`rot-contrast`)
   as text on `background` **and** `surface`. Base16/24 derivation keeps 4.5.
   Tune the palette values only if a check fails, and keep the hue.
7. Templates: `@radius@` wherever a radius is written (`mako`, `fuzzel`,
   `waybar`); rofi padding from `@spacingSm@`/`@spacingXs@` in px, not `em`.
8. ARCHITECTURE: the workspace-table row for `rot-core` (new `rot-theme`
   dependency, `appearance`). "Theme tokens" already names `TextRole`.

**Acceptance:**
- `rg -n '0\.0[68]\b|0\.12\b' crates/rot-ui/src/theme.rs` finds only the two
  constants.
- `rg -n 'weight: *[0-9]|size: Some\(' crates/rot-ui/src/theme.rs` is empty.
- A unit test pins `Metrics` for all three densities (e.g. normal: `sidebar_w
  192`, `bar_h 17`, `mark 15`, `header_h 20`, `dialog_normal 560`).
- `rg -n 'fn find_palette|fn appearance_check' crates/rot-ui` is empty.
- `cargo test -p rot-theme -p rot-core -p rot-ui` passes.

### WP2: rot-ui render and input path

> **Superseded** by `docs/plans/core.md` (C1, C3, C4, C6). Do not build
> this package; it is kept for the audit trail.

**Files (exclusive):** `crates/rot-ui/src/{ui.rs,image.rs,paint.rs}`,
`crates/rot-ui/src/widgets/icon.rs`, `crates/rot-ui/src/core_tests.rs`.

**Change:**
1. `Ui::paint_node`: iterate children by index (re-borrow per child) or
   keep a reusable scratch stack in `Ui`. No `Vec` allocation per node.
2. Icons off the paint path: `image::icon(name, px)` returns the cached image
   or `None` immediately, and queues a miss to one loader thread (bounded
   queue, deduplicated). When the image decodes, the thread calls a
   wake-up hook that the platform layer installs (`Waker`) and damages
   every `Ui`. `paint_icon` paints the fallback (text or nothing) until
   then. Tests keep a synchronous mode (`image::set_sync(true)`).
3. Cache: key `(Arc<str>, u32)` (no per-lookup `String`), with an LRU in O(1)
   (`VecDeque` with generation counters, or an intrusive index).
   Scaled-image results are cached per `(image ptr, w, h)` in the same
   bounded cache, so `Painter::image` resamples once.
4. Relayout scope: `Ui::update` marks the node and its ancestors dirty, and
   `Ui::layout` re-measures only dirty subtrees, using a cached size where a
   node's constraints and content are unchanged. A text change of the same
   measured size repaints only the node.

**Acceptance:**
- A test counts allocations (`#[global_allocator]` counting in a test binary,
  or a `paint_allocs` debug counter) over a 200-node steady-state repaint
  and asserts 0 `Vec` allocations from `paint_node`.
- Test: the first paint of an unseen icon returns without reading the file
  (sync mode off). The image appears after the loader message and a repaint.
- Test: painting a 16 px PNG at 24 px twice resamples once.
- Test: updating one `Label` with an equal-width text re-measures one node
  (counter on `measure`).
- `cargo test -p rot-ui` passes. Pixel tests are unchanged.

### WP3: CLI conventions

**Files (exclusive):** `crates/rot-core/src/fmt.rs`, `apps/rot/src/{main.rs,ui.rs,boot.rs,doctor.rs,pkg.rs,snapshot.rs,sys.rs,profile.rs,backup.rs,theme.rs}`
(output code only, not the theme loader), `apps/rot-install/src/{main.rs,maintain.rs,engine.rs,tui/widgets.rs,tui/mod.rs}`,
`apps/rot-wm/src/main.rs`, `ci/rot-dev.py`.

**Change:**
1. `rot_core::fmt::Table`: `new(headers)`, `numeric(col)`, `row(cells)`,
   `print(&mut impl Write, tty_width: Option<usize>)`. It measures display
   width (graphemes), separates columns with two spaces, right-aligns
   numeric columns and elides only the last column with "…" when a width
   is given. Add `fmt::kv(&[(&str, String)])` for aligned key/value blocks
   and `fmt::severity_tag(Severity-like &str, colour: bool)`. Add a
   `fmt::colour_enabled(stream)` that respects `NO_COLOR` and `TERM=dumb`.
2. Replace every hand-padded table and k/v block listed in G with these
   helpers. Doctor findings use the format in DESIGN §15.
3. One step preview: `rot`'s `show_steps` and `rot-install`'s phase listing
   both print `[n/N] what` and then the indented command line (stderr). There
   is one dry-run ending, `Dry run: nothing was changed.`, and one decline
   ending, `Nothing was changed.`
4. `rot-install`: `-y/--yes`; `--json` for `--list-disks` (array of disks
   with `stable_id`, `size_bytes`, parts and `targets`); exit codes per
   DESIGN §15 (a `Usage` error type like `rot`'s; invalid config = 2); an
   `error:` prefix and bold for TUI errors instead of the accent
   (`tui/mod.rs:224`); the accent only for the focused frame. On
   `TERM=linux`, use bold and reverse only, with no indexed colour.
5. (Byte formatting is unified in WP11, which owns `rot-storage` and
   ARCHITECTURE in Batch 4.)
6. `rot-wm check-config`: an invalid configuration exits 2, and other
   failures exit 1.
7. `ci/rot-dev.py`: progress and status lines go to stderr (a `note()`
   helper). Results such as fingerprints and paths go to stdout.
   Lowercase-after-prefix error format is unchanged.
8. Usage errors: print the error and `Try '<prog> --help' …` instead of
   the whole usage text (clap does this by default; for argparse, keep its
   default).

**Acceptance:**
- `rg -n '\{:<[0-9]+\}|\{[a-z_]+:<[0-9]+\}' apps/rot/src apps/rot-install/src`
  is empty.
- `rot doctor --json` and `rot status --json` output is unchanged (a
  snapshot test on one fixture).
- `rot-install --list-disks --json --dry-run` prints valid JSON (parser test
  on a fixture snapshot).
- Tests for `Table`: numeric alignment, elision only on the last column, no
  elision without a width, and the header shown only for ≥ 3 columns.
- `rg -n 'dry run' apps/rot apps/rot-install -i` shows only the one
  wording.
- `python3 -m mypy --strict ci/rot-dev.py` passes.

---

## Batch 2: toolkit (3 builders in parallel; needs Batch 1 merged)

### WP4: Controls and feedback adopt the metrics

**Files (exclusive):** `crates/rot-ui/src/widgets/{progress.rs,meter.rs,chart.rs,status.rs,slider.rs,checkbox.rs,radio.rs,switch.rs,menu.rs,combo.rs,spinbox.rs,search.rs,text_input.rs,button.rs,toolbar.rs,breadcrumbs.rs,tooltip.rs,separator.rs}`,
`crates/rot-ui/src/widget_tests.rs`.

**Change:**
1. Bars: `metrics.bar_h` in progress, meter, chart, status and slider (the
   six sites in A).
2. Indicators: `metrics.mark` in checkbox and menu. Move the check-mark path
   to one `pub(crate) fn check_path(w, h)` in `checkbox.rs`, and have
   `menu.rs` call it.
3. Arrow, button and glyph widths: one `pub(crate) fn arrow_w(m) =
   metrics.mark` used by combo, spinbox and search (× glyph). Delete the
   fractions 0.5, 0.7, 0.22 and 0.3.
4. Context-menu fallback position (`menu.rs:1172`): the widget's focus or
   cursor rectangle origin, or its top-left plus `(m.sm, m.sm)`.
5. No `String` allocation per paint in combo, slider and spinbox: compare
   against the cached key without building the string (format into a
   reusable `String` buffer kept in the widget).
6. Status-bar fields and the toolbar overflow use `TextRole::Caption`. The
   tooltip uses `Caption`. Buttons keep `Body`.
7. `Toolbar`: height `metrics.toolbar_h`, gap `xs`, and icons at
   `icon_sm` via `paint_icon`.

**Acceptance:**
- `rg -n 'control_h \* 0\.[0-9]' crates/rot-ui/src/widgets` is empty.
- `rg -n 'move_to\(w \* 0\.2' crates/rot-ui/src` has exactly one match.
- The existing exact-pixel tests pass, updated only where a size changes
  on purpose. Each changed number gets a comment naming the metric.
- `cargo test -p rot-ui` passes.

### WP5: Data views, stacks, dialogs and standards

**Files (exclusive):** `crates/rot-ui/src/widgets/{list.rs,table.rs,table_tests.rs,tree.rs,icon_grid.rs,stack.rs,scrollbar.rs}`,
`crates/rot-ui/src/{dialog.rs,standard.rs,popup.rs,table_ui_tests.rs}`,
`crates/rot-ui/src/wayland/dialogs.rs`.

**Change:**
1. Row icons: `metrics.row_icon()` in list and table, replacing `row_h - 4.0`.
2. `IconGrid`: default `icon_size = metrics.icon_lg`, with the line height
   from one measured line (`TextLayout::height` of a cached "Ag" layout),
   not `* 1.4`.
3. Table bold cells and headers: `TextRole::Strong`. Tree indent stays a
   function of `row_h` (it is geometry), but name it `INDENT_ROWS = 0.75`.
4. `SidebarStack` and `Tabs` text inset = `look.pad_x` (the `list` look:
   `sm`). The default sidebar width is `metrics.sidebar_w` when none is
   given, and `sidebar_width(f32)` stays for content-driven cases.
5. Dialogs: `DialogWidth::{Narrow, Normal, Wide}` resolved from metrics.
   `DialogSpec::width(DialogWidth)` replaces `width(f32)` (keep
   `width_px(f32)` only if a caller truly needs it). The default is `Narrow`
   for `MessageDialog` and `Normal` for `DialogSpec::new`. `help_dialog` is
   `Normal`.
6. `ButtonRole::Destructive`: placed like `Primary`, with the label in
   `Tone::Urgent` and initial focus on Cancel. `MessageDialog::destructive()`
   sets it. The primary button gets `LookOverride { text: Some(Strong) }`.
7. A "Close"-only dialog is always `Cancel`. Assert this with a test
   (`standard.rs`).

**Acceptance:**
- `rg -n 'row_h - 4|1\.4\b|width: 420|\.width\(560' crates/rot-ui/src` is
  empty.
- Tests: a destructive dialog focuses Cancel and Enter does not confirm; the
  button order is Secondary | gap | Cancel | Primary/Destructive; dialog
  width follows density.
- Exact-pixel table tests pass, updated where the bold weight changes the
  header width.

### WP6: New feedback and form building blocks

**Files (exclusive):** `crates/rot-ui/src/widgets/{label.rs,placeholder.rs (new),banner.rs (new),form.rs (new),mod.rs}`,
`crates/rot-ui/src/{chrome.rs (new),lib.rs}`, `crates/rot-ui/src/container_tests.rs`, `docs/ARCHITECTURE.md` (Gaps rows only).

**Change:**
1. `Label::control()`: the label measures at least `control_h` high and
   centres its line like a control, so its baseline equals the
   neighbouring control's. Add `Label::role(TextRole)`. Keep `wrap(bool)`
   and `tone(Tone)`, and add only the shorthand `Label::muted()`, which the
   apps already call. Apps write `.wrap(true)`.
2. `Placeholder`: `empty(headline, detail)`, `error(headline, detail)`,
   `loading(detail)`, `.icon(name)` at `icon_xl`, `.action(label,
   command)` which emits `Event::Command`. It is centred, with `Heading` +
   `Body muted`, a gap of `sm`, and `xxl` around it. It is accessible as
   Role::Status.
3. `Banner`: an inline strip (`Tone::Urgent/Warning/Info`) with a message,
   an optional action button and a dismiss ×, a 1 px frame in the tone, and
   `surface` as its fill. It is not a popup.
4. `PropertyList`: rows of key (`muted`, width `form_label_w`) and value
   (`Body`, wrapping, selectable via Ctrl+C on the focused row), used for
   read-only facts.
5. `chrome.rs`: `page(ui, parent) -> Id<Container>` (column, pad `md`, gap
   `sm`, stretch, grow), `action_bar(ui, parent)` (row, gap `sm`, centre),
   `section(ui, parent, title) -> Id<Container>` (`Title` label + separator,
   gap `sm`, sections separated by `xl`), `form_row(ui, parent, label,
   description) -> Id<Container>` (label column `form_label_w` with
   `Label::control()`, description in `Caption muted`, control cell
   `form_control_w`), and `fn arg_error(prog, msg) -> !` printing the
   one-line usage error and exiting 2 (shared by the GUI apps' `main.rs`).
6. Update `ROT-GAP(ui-feedback)` in `widgets/mod.rs` and the Gaps table:
   only notifications remain open (the shell owns them).

**Acceptance:**
- A pixel test shows the baseline of `Label::control()` beside a `TextInput`
  at scales 1 and 1.5 within 0 physical px.
- Tests cover each `Placeholder` state's measure (centred, within `xxl`),
  the `Banner` action emitting its command, and the `PropertyList` copy
  request.
- `ci/rot-dev.py check-gaps` reports nothing new. Its two current reports
  are pre-existing false positives: it reads the branch names in the
  ARCHITECTURE "Next" table as gap ids.

---

## Batch 3: apps (3 builders in parallel; needs Batch 2 merged)

### WP7: Rot Settings

**Files (exclusive):** `apps/rot-settings/**`.

**Change:**
1. **Restore the build first.** There are 32 errors from the rot-ui API
   renames: `text()/set_text()/with_text()` → `value()/set_value()/with_value()`,
   `List::select` → `set_value`, `set_selected`/`set_on` → `set_value`,
   `Button::set_disabled` → `Ui::set_disabled`, `Label::wrap()` →
   `wrap(true)`, and `Label::muted()` (provided by WP6). Run `cargo check -p rot-settings` once to list
   them.
2. Window: `standard_menu_bar` (File, Edit › Preferences off, Help).
   `SidebarStack` with the default width replaces the `List` sidebar. Search
   becomes a `SearchField` in the toolbar strip. Status becomes a
   `StatusBar` (owner-tagged messages map to
   `StatusBar::clear_message_if`).
3. Delete `ClipSink`, and copy with `ui.set_clipboard(text)`.
4. Wi-Fi password, PIN and passkey dialogs use `DialogSpec::password_field` /
   `text_field` and `DialogResult::take_text`. Delete `SecretField`, and wipe
   the taken `String` with `rot_ui::wipe` after use.
5. Forms: `chrome::section` and `chrome::form_row`. Delete `CONTROL_W` and
   `KEY_W`. `Kind::Value` rows become one `PropertyList` per section.
   Headings use `TextRole::Title`, and the 700 weight goes away.
6. The empty search result becomes `Placeholder::empty("No settings match
   “q”", "Check the spelling or clear the search.")`.
7. Keys: a `[keys]` table in `settings.toml` with `config::KEYS` and
   `rot_ui::bind_keys`. Category navigation is `SidebarStack`'s
   Ctrl+PageUp/PageDown. Delete `prev-category`/`next-category` and
   Alt+Up/Down. Update `main.rs` USAGE.
8. `ui.update(id, |w| w.set_value(v))` everywhere a value may be unchanged
   (25 `get_mut` sites).
9. The appearance accent preset "Cherry blossom" is `#d8a0b4`. The
   "Could not read the default" message becomes "Cannot read the default
   application: …".
10. `store.rs` `appearance_check` → `rot_core::appearance::appearance_check`.
11. `main.rs`: unknown arguments go through `rot_ui::chrome::arg_error`.

**Acceptance:**
- `cargo test -p rot-settings` and `cargo clippy -p rot-settings` pass.
- `rg -n 'MenuBar::new|ClipSink|SecretField|CONTROL_W|KEY_W|700\.0|Alt\+Up|prev-category|#e6a1b4' apps/rot-settings/src`
  is empty.
- A test opens a page with a ComboBox focused, sends Alt+Down and asserts
  that the combo opened and the category did not change.

### WP8: Rot Explorer

**Files (exclusive):** `apps/rot-explorer/**`.

**Change:**
1. **Restore the build** (26 errors: `Cell::bold()` → `bold(true)`, `Cell::fg`
   → `tone`, `Column::sortable()/numeric()` → `(true)`, `TextInput`
   value API, `List::select`, `Button::set_disabled`,
   `Event::RowContext` struct fields, `Label` helpers).
2. `DirModel` stores no colours. Cells use `Tone::Urgent` for broken links
   and `Tone::Muted` for hidden files. Directory names use `bold(true)`
   (`Strong`).
3. Chrome: `standard_menu_bar` with File, Edit, View and Go as app menus, in
   sentence case ("New folder", "Open terminal here", "Move to Trash",
   "Delete permanently…", "Select all", "Show hidden files"). A `Toolbar`
   holds back, forward and up (icons `go-previous`, `go-next`, `go-up` with
   text fallback) and then `Breadcrumbs` (Ctrl+L swaps in the location
   `TextInput`). A `StatusBar` gets the item count message and permanent
   fields for free space and selection; file operations use its progress
   slot with Cancel.
4. Delete `widgets.rs` `Host` and `Mirror`. Use `ui.set_clipboard`,
   `ui.paste_as`, `ui.open_menu_at` and dialog fields + `DialogResult` for
   rename, new folder and location.
5. Sidebar: a container of width `metrics.sidebar_w`, no padding, with the
   `List` of places (icons at `row_icon`).
6. Dialogs: `DialogWidth` (conflicts → Wide, properties and rename →
   Normal). "Close" → `ButtonRole::Cancel`. Properties uses
   `PropertyList`. "Delete permanently" and "Empty Trash" use
   `MessageDialog::destructive()`.
7. The unreadable-folder state is `Placeholder::error("Cannot read <dir>",
   "<why>. Choose another folder or check its permissions.")` with "Go
   home". An empty folder shows `Placeholder::empty("This folder is empty",
   "")`. Trash empty shows "Trash is empty".
8. Move the `fs::metadata` at `app.rs:1685` into the properties totals worker.
9. `update` instead of `get_mut` where the value may be unchanged.
10. `main.rs`: `chrome::arg_error`.

**Acceptance:**
- `cargo test -p rot-explorer` and `cargo clippy -p rot-explorer` pass.
- `rg -n 'MenuBar::new|struct Host|struct Mirror|ui.activate|\.width\((190|560|620|680)|muted: Rgba|urgent: Rgba|New &Folder|Select &All' apps/rot-explorer/src`
  is empty.
- A test asserts that the breadcrumb `SelectionChanged` navigates, that the
  toolbar back command is disabled at history start, and that a destructive
  dialog focuses Cancel.

### WP9: Rot Monitor, Rot Software, Rot Launcher

**Files (exclusive):** `apps/rot-monitor/**`, `apps/rot-software/**`, `apps/rot-launch/**`.

**Change:**
1. Delete the local `bar()`/`page()` and use `rot_ui::chrome::{page,
   action_bar}` (content pad `md`).
2. `SidebarStack::new(TITLES)` without `sidebar_width(130.0)`, giving
   `metrics.sidebar_w`.
3. Monitor Resources: the "Waiting for the first sample" label becomes
   `Placeholder::loading` (shown after 150 ms). Value rows (`app.rs:905-922`)
   become a `PropertyList`. The sparkline width `160` becomes
   `metrics.sidebar_w * 0.75` or a content measure in a named const with a
   comment. The logs unit field is `Layout::default().width(m.form_label_w)`.
4. Software: `details_table` becomes `PropertyList`. The hint "Enter opens a
   group." becomes the group table's empty/placeholder text or a status
   message. The Updates empty state is `Placeholder::empty("No updates",
   "The system is up to date.")`, and search with no results gets the
   no-results placeholder. Package removal confirmations use
   `MessageDialog::destructive()`.
5. Every status-message wording follows DESIGN §14 ("Cannot …").
6. Launcher: row icons via `row_icon`. The result list's empty state is a
   muted single line "No matching applications" (a Placeholder is too big
   for a launcher).
7. `main.rs` (all three): `chrome::arg_error`.

**Acceptance:**
- `cargo test -p rot-monitor -p rot-software -p rot-launch` and clippy pass.
- `rg -n 'fn page\(|fn bar\(|sidebar_width\(130|Waiting for the first sample|width\(1[0-9]0\.0\)' apps/rot-monitor/src apps/rot-software/src`
  is empty, except for table `Column` widths.
- A Software test asserts the Updates placeholder appears with zero updates.

---

## Batch 4: session (2 builders in parallel; needs Batch 3 merged)

### WP10: rot-shell (bar, notifications, calendar)

> **Superseded** by `docs/plans/core.md` C10, which rebuilds the shell on
> toolkit widgets instead of caching its private painter. Do not build
> this package; it is kept for the audit trail.

**Files (exclusive):** `apps/rot-shell/**`, plus one public helper in
`crates/rot-ui/src/widgets/button.rs` (see 4). No other Batch 4 package
touches rot-ui.

**Change:**
1. Bar layout cache: keep `(segment text, style, scale) → TextLayout` per
   segment. `paint_bar` measures from the cache, and reshapes only changed
   segments (the clock changes one). Repaint only the damaged segment
   rectangles: the bar view reports per-segment damage (`Cx::repaint_rect`).
   Allocate `hits` once and reuse it.
2. Delete `icons.rs`'s `Image`, `load_png` and `fit`, and `shell.rs`'s `blit`.
   Tray icons resolve through `rot_ui::image::icon` / `Image::from_rgba` (for
   SNI pixmaps) and paint with `Painter::image`.
3. Delete the shell's `Tone`: segments carry `rot_ui::Tone` plus an
   `inverted: bool` (current tag) mapped to `selection`/`selection_text`.
   An urgent fill uses `urgent`/`urgent_text`.
4. Notifications: normal cards have a 1 px `separator` frame and critical
   cards a 1 px `urgent` frame. **No accent.** The summary is
   `TextRole::Strong`, the app name and time `Caption muted`, the body
   `Body`. Action buttons draw with the `button` look through the shared
   `control_frame`: add `pub fn paint_button(cx, look, rect, label,
   pressed)` to `widgets/button.rs`, used by `Button::paint` itself, so
   there is one implementation. Store notifications by
   reference or `Rc`, so neither layout nor paint clones them.
5. All `1.0`/`2.0` border literals become `metrics.border` / `line_px`.
   Card insets are `md`/`sm`.
6. Calendar: cache the cell metrics and the 1–31 and weekday layouts per
   scale/theme (invalidate on `invalidate`). Today is inverted (selection),
   as now. Add a `// reference for ROT-GAP(ui-inputs) date picker` note.
7. `main.rs`: `chrome::arg_error`. Use `update` instead of `get_mut`.

**Acceptance:**
- A test shows two consecutive `paint_bar` calls with only the clock text
  changed shape exactly one segment (counter on the layout cache).
- `rg -n 'fn blit|fn load_png|pub enum Tone|700\.0|colors\.focused' apps/rot-shell/src`
  is empty.
- `cargo test -p rot-shell` and clippy pass.

### WP11: rot-wm look and the `rot` appearance loader

**Files (exclusive):** `apps/rot-wm/src/{theme.rs,titles.rs,render.rs,state.rs,config.rs}`,
`apps/rot-wm/data/wm.toml`, `crates/rot-layout/src/{tree.rs,state.rs}` (header param only),
`apps/rot/src/{theme.rs,sys.rs,main.rs}` (loader only), `crates/rot-storage/{Cargo.toml,src/units.rs}`
and the callers of `units::human_bytes`/`decimal_bytes` (`crates/rot-storage/src/**`,
`crates/rot-install/src/**`, `apps/rot-install/src/**`), `docs/ARCHITECTURE.md`.

**Change:**
1. `rot-wm/src/theme.rs`: delete `data_dir`, `appearance_check` and
   `find_palette`, and call `rot_core::appearance::load_tokens`.
   `text_on_focused` = `tokens.colors.accent_text`. Keep `Colors::fallback`.
2. Tab/stack header height comes from tokens: wm sets
   `TreeParams::header_height = spacing.control_height − spacing.sm` on
   theme load and reload (rot-layout keeps 20 as the pure default, which is
   the same value at normal density). The title inset is `spacing.sm` (not
   `PAD = 6.0`), and the title size is `Typography::size(Body)`, shrunk to fit
   as now.
3. `wm.toml`: `gaps_inner = 4` and `gaps_outer = 4`, with a comment that gaps
   follow the 4 px grid. Update the config test that pins 3.
4. `apps/rot`: `theme::find_palette`, `current_tokens` and `sys::appearance_check`
   call `rot_core::appearance` and are deleted locally. `main.rs::data_dir`
   becomes a re-export if other modules use it.
5. One byte formatter: `rot-storage` gains a `rot-core` dependency. This is
   acyclic, because rot-core does not depend on rot-storage; record it in the
   ARCHITECTURE workspace table. Delete `units::human_bytes`,
   `decimal_bytes` and `human_bytes_both`, and have callers use
   `rot_core::fmt::{bytes, bytes_decimal}`. Plan descriptions and receipts
   change text only where the old formatter printed `.0`; update the
   storage tests that pin strings.

**Acceptance:**
- `rg -n 'fn find_palette|fn appearance_check|fn data_dir' apps/rot-wm/src apps/rot/src crates/rot-ui/src`
  is empty, and the definitions exist only in `crates/rot-core/src/appearance.rs`.
- `rg -n 'PAD: f32 = 6|gaps_(inner|outer) = 3' apps/rot-wm` is empty.
- `rg -n 'fn human_bytes|fn decimal_bytes' crates apps` is empty.
- `cargo test -p rot-wm --features compositor`, `-p rot-layout`, `-p rot`,
  `-p rot-storage` and `-p rot-install` pass.

---

## After the batches

- Add a static guard, `ci/rot-dev.py check-design` (a small subcommand
  using `rg`-like scanning in Python), that fails on these patterns in
  `apps/` and `crates/rot-ui/src/widgets`: colour hex literals,
  `weight: 7`/`700.0`, `control_h \* 0\.`, `MenuBar::new(` outside
  `standard.rs`, `\.width\([0-9]+\.0\)` on `Layout` (not `Column`), and
  `Space::Px`. This keeps cohesion from regressing. It is one package, for
  one builder, after Batch 4.
- Record the DESIGN.md adoption in the ARCHITECTURE Status table (rot-ui
  row and each app row) as each batch merges.
