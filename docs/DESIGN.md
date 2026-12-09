# Rot design system

The one design system for everything Rot draws or prints: the compositor
(`rot-wm`), the toolkit (`rot-ui`), the shell, the apps and the command-line
tools. `docs/ARCHITECTURE.md` stays the contract for boundaries; this file
is the contract for look, layout, wording and terminal output. Every rule
here names the token or API that implements it. A rule that names something
marked **(to add)** is planned work in `docs/plans/ux-cohesion.md`. Until
it lands, follow the rule with the nearest existing token, never with a
literal.

Character: near-black, flat, rectangular, quiet. One accent, a muted cherry
blossom (`#d8a0b4` dark, `#a8506e` light), and it marks focus only. Density
comes from alignment and rhythm, not from decoration. Speed is part of the
look: nothing waits for an animation.

## 1. Sources of truth

| Layer | Owns | Read through |
|---|---|---|
| `rot_theme::Tokens` | colours (`Roles`), `accent_fg`, `Typography`, `TextRole` scale, `Density` → `Spacing`, `Motion` | `rot_ui::Theme::tokens`, `rot-wm` `theme::Look`, `@role@` templates |
| `rot_ui::Metrics` | the toolkit's resolved sizes in logical px (spacing steps, `control_h`, `border`, `bevel`, `scrollbar`) | `cx.theme.metrics`, `Space::*` |
| `rot_ui::Look` | per widget family: colours, edge, padding, font role | `Theme::<family>`, `LookOverride`, `Ui::set_app_style` |
| `rot_core::fmt` | every human-readable number, size, duration and date (GUI and CLI) | `fmt::bytes`, `fmt::count`, `fmt::datetime` … |

Rules that apply everywhere:

- No literal colour, font family, font size, weight, spacing or duration in
  a component. Literals are allowed only for content measures (a table
  column's default width, a meter's warning threshold) and for maths that
  is not design (`/ 2.0` to centre).
- An app restyles through `LookOverride` or `Ui::set_app_style`, never by
  painting its own version of a toolkit widget.
- A new size that more than one widget needs becomes a `Metrics` field
  derived from `Spacing`, not a constant in a widget file.
- `appearance.size`, `appearance.density` and `appearance.motion` must take
  effect live in every component (`Ui::set_tokens` on change). Nothing may
  cache a resolved colour or size past a theme change. Store a `Tone` or a
  `TextRole`, not an `Rgba` or an `f32`.

## 2. Spacing

A 4 px grid at normal density. All spacing is a step of `Spacing` (rot-theme),
exposed as `Metrics` fields and `layout::Space` steps (rot-ui).

| Token | `Space` | Multiple | Compact (u=3) | Normal (u=4) | Comfortable (u=5) | Use |
|---|---|---|---|---|---|---|
| `xs` | `Xs` | 1u | 3 | 4 | 5 | label ↔ its own control or description; icon ↔ text; toolbar item gap |
| `sm` | `Sm` | 2u | 6 | 8 | 10 | between controls in a row; between rows of a form; text inset in rows, cells and buttons' minimum |
| `md` | `Md` | 3u | 9 | 12 | 15 | label column ↔ control column; content-area padding; button text inset |
| `lg` | `Lg` | 4u | 12 | 16 | 20 | dialog padding and dialog body ↔ button row |
| `xl` | `Xl` | 6u | 18 | 24 | 30 | between sections of a page |
| `xxl` | `Xxl` **(to add to `Metrics`/`Space`)** | 8u | 24 | 32 | 40 | empty-state block ↔ its surroundings; first-run pages |
| `control_height` | `Metrics::control_h` | — | 24 | 28 | 34 | buttons, entries, combos, list/table/menu rows, menu bar, sidebar rows |

`Space::Px` is for content measures only (never for padding or gaps).

Derived sizes. All of these are **(to add)** as `Metrics` fields, computed
from `Spacing` in `Metrics::from_tokens`. They replace the literals listed in
the plan.

| Metric | Value | Replaces |
|---|---|---|
| `bar_h` | `round(0.6 × control_h)` | the `* 0.6` bar heights in progress, meter, chart, status and slider |
| `mark` | `round(0.55 × control_h)` | the check/radio indicators in checkbox and menu |
| `header_h` | `control_h − sm` (18/20/24) | the compositor tab/stack header (`rot_layout` `header_height` 20) |
| `toolbar_h` | `control_h + 2·xs` | the height of a toolbar strip |
| `sidebar_w` | `48u` (144/192/240) | sidebars of 130, 190 and 200 px |
| `form_label_w` | `50u` (150/200/250) | Settings `KEY_W` |
| `form_control_w` | `75u` (225/300/375) | Settings `CONTROL_W` |
| `dialog_narrow` / `dialog_normal` / `dialog_wide` | `100u` / `140u` / `195u` (400/560/780 at normal) | dialog widths 420, 560, 620, 680 and 780; `DialogWidth::{Narrow, Normal, Wide}` resolves them. Wide is 195u so the file dialog (places pane, three table columns and a preview-sized name column) fits without scrolling |
| `search_w` / `value_w` | `50u` / `30u` (200/120 at normal) | toolbar search fields and short value labels (Explorer, Monitor, Clock) |
| `icon_sm` / `icon_md` / `icon_lg` / `icon_xl` | 16 / 24 / 48 / 64, fixed: icon themes ship these sizes | `row_h − 4`, `icon_size: 48` |
| `row_icon` | `icon_sm` if `control_h < 32`, else `icon_md` | icons in list, table and menu rows |

## 3. Type

One family for the UI (`Typography::ui_family`, default Inter) and one mono
family (`mono_family`, default IBM Plex Mono). The scale is
`rot_theme::TextRole`, and `Typography::size(role)` / `Typography::weight(role)`
derive it from `appearance.size`:

| Role | Size (base 14) | Weight | Use |
|---|---|---|---|
| `Caption` | round(6/7 × base) = 12 | 400 | status-bar fields, hints under controls, counts, timestamps in cards |
| `Body` | base = 14 | 400 | default for every widget |
| `Strong` | base = 14 | 600 | emphasis in rows (directories), notification summaries, the primary dialog button |
| `Title` | round(8/7 × base) = 16 | 600 | section titles in a page, card titles |
| `Heading` | round(10/7 × base) = 20 | 600 | page title, empty-state headline; at most one per view |
| `Mono` | `mono_size_px` = 13 | 400 | paths, commands, package names in previews, logs |

- There are two weights: `WEIGHT_REGULAR` (400) and `WEIGHT_STRONG` (600).
  700 is not used.
- Line height is the font's own (`TextStyle::line_height = 1.0`). Never
  multiply the font size by a guess (`ui_size_px * 1.4`). Read
  `TextLayout::height()` or one measured line.
- Numbers that change or align in columns use tabular numerals: `Cell::number`,
  numeric `Column`, clocks, meters.
- Italic is for quoted user content only (notification markup).
- Widgets take a role, not a size: `Look::font` + `Look::size` become
  `Look::text: TextRole` **(to add)**, and `LookOverride::text(role)` replaces
  `size`/`weight` overrides.
- Baselines: text that sits next to a control has the control's height and
  is centred the same way (`text_origin`). In practice the label of a form
  row is a `Label` with `min_h = control_h` **(to add as `Label::control()`)**,
  so its baseline matches the control's text. Wrapped descriptions start
  one `xs` below.

## 4. Shape, borders, elevation

- **Radius: 0.** `Spacing::radius` is 0, and outward templates read
  `@radius@`. Nothing is rounded: no controls, popups, notifications,
  windows or selection.
- **Borders and bevels** are `Metrics::border` and `Metrics::bevel`, 1 logical
  px snapped to whole physical px (`line_px`, `PaintCx::line`). Edges come
  from `Edge`: `Flat` (labels, toolbar buttons at rest), `Border` (popups,
  menus, tooltips, meters, notification cards), `Raised` (buttons, headers,
  scrollbar thumbs) and `Sunken` (entries, check boxes, pressed or checked
  toolbar items).
- **Window borders** belong to the compositor: `wm.toml border_width`
  (default 2) in `focused`, `unfocused` or `urgent`, with a bevel from 3 px.
  Apps draw no outer frame. The launcher's 1 px accent frame is the one
  exception: it is a focused, borderless layer surface.
- **Elevation: none.** No shadows, no blur, no translucency. Depth is the
  surface ladder, from deepest to highest: `sunken` (inputs, troughs) <
  `background` (window) < `surface` (lists, sidebars, popups, cards) <
  `raised` (buttons, headers). A floating surface (menu, tooltip, combo
  popup, notification) is `surface` plus a 1 px `separator` frame.
- **Separators** are `Separator::horizontal()` / `vertical()` (1 px
  `separator`) between toolbar and body, between sidebar and content, and
  above the status bar (the `StatusBar` draws its own). Never use a separator
  where a spacing step would do.

## 5. Colour

Roles are `rot_theme::Roles`. The toolkit maps them per family in
`Theme::from_tokens`, and apps choose a `Tone`, never a colour.

| Role | Meaning | Where |
|---|---|---|
| `background` | window | `Theme::window`, status bar, shell bar |
| `surface` | content panes and floating panels | list, sidebar, menu, tooltip, notification card |
| `raised` / `sunken` | controls up and in | buttons and headers / entries, troughs, pressed |
| `text` / `muted` | primary and secondary text | `Tone::Normal` / `Tone::Muted` |
| `separator` | 1 px rules and frames | `Edge::Border`, `Separator` |
| `focused` = `accent` | **focus only**: focus ring, focused window border, focused tab, launcher frame | `Look::focus` |
| `accent_fg` | accent legible as text (≥ 4.5:1) | `Tone::Accent`, for a focused item's text only |
| `accent_text` | text on an accent fill | wm focused-tab title |
| `unfocused` | inactive indicators, disabled text **(to adopt)** | wm unfocused border, disabled controls |
| `selection` / `selection_text` | monochrome inversion (`text` on `background` swapped) | selected rows, current day, current tag, value text over a meter fill |
| `urgent`, `warning`, `success`, `info` + `*_text` | state | `Tone::Urgent/Warning/Success/Info` as text; fill with `*_text` on it for badges and the shell's urgent segments |
| `bevel_light` / `bevel_dark` | 1 px raised/sunken edges | `Edge::Raised/Sunken` |

Rules:

- The accent never marks anything that is not focus. It is not used for
  highlights, links, headings, notification borders, errors or "selected".
  An error is `urgent`, never the accent.
- Selection is an inversion, not a tint. Hover is the base colour mixed 6 %
  toward `text`, and a pressed or dragged item is mixed 12 %. These become the
  named constants `HOVER_MIX` / `PRESS_MIX` in `rot_ui::theme` **(to add)**,
  which replace the four 0.06 values, the toolbar's 0.08 and the
  scrollbar's 0.12.
- Disabled = `fg` → `unfocused`, no hover or press change (`PaintCx::look`).
  Today it uses `muted`, which makes disabled controls look like secondary
  text. That changes **(to adopt)**.
- State colour plus a word: never signal state by colour alone. An urgent
  row also says "failed", and a meter also prints its value.

Contrast minimums (WCAG 2), enforced by `rot-theme/tests/themes.rs` for
every shipped palette and by derivation for Base16/24 imports:

| Pair | `rot` | `rot-contrast` |
|---|---|---|
| `text`, `muted` on `background` and `surface` | ≥ 4.5 | ≥ 7 |
| `urgent`/`warning`/`success`/`info` **as text** on `background` and `surface` | ≥ 4.5 (the test checks 3.0 today: tighten) | ≥ 7 |
| each `*_text` on its state fill; `selection_text` on `selection`; `accent_text` on `accent`; `accent_fg` on `background` | ≥ 4.5 | ≥ 7 |
| `focused`, `unfocused` against `background` and `surface` (non-text indicators) | ≥ 3 | ≥ 4.5 |
| `separator`, bevels | decorative, no minimum | — |

## 6. Motion

Budget: `Motion::duration_ms` (90 ms) is the ceiling for any transition,
and `appearance.motion = false` makes every duration 0
(`Motion::effective_duration_ms`). All of it is configuration under
`[appearance]`: `motion` (on/off), `motion_ms` (1..=500), `easing`
(`linear`, `ease-out`, `ease-in-out`) and `sweep_ms` (200..=10000, one
indeterminate sweep). Animation runs only on the frame clock
(`rot_ui::Tween`, `Widget::frame`): a frame callback is requested only while
a widget asked for one and the surface is visible, and with motion off
animations jump to their end and request none. Delays and expiries are
`Cx::set_timer` timers, never polling.

| Interaction | Duration |
|---|---|
| hover, press, focus, selection, check, toggle | 0: the next frame |
| opening and closing menus, popups, combos, tooltips, dialogs | 0 (no fade or slide) |
| page and tab switches, sidebar navigation, window map/unmap, workspace switch | 0 |
| scrolling (wheel, keys, scrollbar) | 0: jump to the target offset; no smoothing or inertia |
| indeterminate progress | continuous sweep on the frame clock (`sweep_ms`), only while visible; static stripes with motion off |
| tooltip delay | `tooltip_delay_ms` (6 × duration ≈ 540 ms): waiting, not animation, so it applies with motion off too |
| notification expiry, debounce | timers through `Waker::send_after`, never animation |

Latency budgets (the "snappy" contract):

- Input to the presented frame within one output frame. Handlers never block:
  file, D-Bus, pacman and process work goes to a worker and returns through
  `Waker` (ARCHITECTURE "Performance").
- Paint is damage-limited. A hover or selection change repaints the rows
  involved (`Cx::repaint_rect`), not the widget, and never the window.
- No text shaping in a steady-state paint. Layouts are cached per string
  and scale (`keyed_layout`, `TextCache`) and rebuilt only on change or
  `invalidate`.
- No disk reads or image decoding in `paint`. Icons resolve and decode off
  the paint path, and a missing icon paints its fallback first and repaints
  when ready **(to add)**.
- Cold start to first frame: launcher ≤ 100 ms, apps ≤ 250 ms on the
  reference x86_64 machine. `rot-launch` already measures this
  (`t_ui`, `t_scan`).

## 7. Focus

- Ring: a `Metrics::border`-wide frame in `focused`, drawn inside the edge
  (`control_frame` / `control_frame_ring`), only while the window has
  keyboard focus (`cx.window_focused`). Every focusable widget uses this one
  function. A widget with several boxes draws one ring (slider thumb,
  spin box).
- Rows: the cursor row of a `List`, `Table` or `Tree` gets the ring inside the
  row, and selected rows are inverted. Both can apply at once.
- Order: focus follows reading order (tree order); RTL mirrors it.
  Opening a dialog focuses its first field, else its primary button
  (`DialogState::build`). Closing it returns focus to the opener.
- Never remove the ring for looks. Pointer clicks focus too, and the ring
  shows: it is the only focus cue Rot has.

## 8. Density

`appearance.density` (`compact` / `normal` / `comfortable`) scales `unit`
and `control_height` together. A component is density-correct when:

- every gap and padding is a `Space` step, and every height is
  `control_h` or a derived metric;
- rows (list, table, tree, menu, sidebar) are exactly `control_h`: one
  row height per density, no per-app row heights;
- content measures (column widths, fixed field widths) are the only px
  values, and they are multiples of 4;
- nothing clips at compact with `appearance.size = 16`. Every widget's
  `measure` derives its height from text metrics or `control_h`, whichever
  is larger.

## 9. Window anatomy

Rot windows have no client title bar (the compositor tiles and draws the
border). From top to bottom:

```
┌──────────────────────────────────────────────────────────────┐
│ Menu bar               standard_menu_bar(MenuSpec)  control_h │
├──────────────────────────────────────────────────────────────┤
│ Toolbar (optional)     Toolbar / Breadcrumbs / SearchField    │  toolbar_h, pad_x sm, gap xs
├──────────────────────────────────────────────────────────────┤  Separator
│ Sidebar   │ Content                                           │
│ sidebar_w │ pad md, sections gap xl, rows gap sm              │
│ (Sidebar- │ page title: Heading (optional)                    │
│  Stack or │ section title: Title + Separator                  │
│  List)    │                                                   │
├──────────────────────────────────────────────────────────────┤
│ Status bar             StatusBar                control_h + 1 │
└──────────────────────────────────────────────────────────────┘
```

- **Menu bar**: always `rot_ui::standard_menu_bar`, which gives File (… Close,
  Quit), Edit (… Preferences), View, the app's menus, then Help (Help … About).
  No app builds its own `MenuBar::new(vec![…])`.
- **Toolbar**: `rot_ui::Toolbar` for commands, `Breadcrumbs` for location,
  `SearchField` for filters. It is a single strip, and filters for one page
  sit in that page's action bar instead (below).
- **Sidebar**: category navigation is `SidebarStack` (Settings, Monitor,
  Software). An object list such as Explorer's places is a `List` in a
  container of width `sidebar_w` with no extra padding. The background is
  `surface`, rows are `control_h` and the text inset is `sm`.
- **Content**: pad `md`. A page is a column: an optional action bar
  (`Layout::row().gap(Sm).align(Center)`, buttons left and filters
  growing), then the data view, which grows. Sections are separated by
  `xl` and titled with `TextRole::Title` and a separator. These helpers
  become **(to add)** `rot_ui::chrome::{page, action_bar, section}`,
  replacing the copies of `page()` and `bar()` in Monitor and Software.
- **Forms** (Settings, Properties, Preferences): two columns, label
  (`form_label_w`, `Label::control()`, description below in `Caption`
  `muted`) and control (`form_control_w`). Read-only facts use the same
  grid as a property list **(to add `PropertyList`)**: key `muted`, value
  `Body`, selectable or copyable.
- **Status bar**: always `StatusBar`: a transient toned message on the left,
  permanent keyed fields on the right in `Caption`, and the progress slot with
  Cancel. Configuration problems (`file: key: message`) appear here.
  It never holds a `Label` row.

Table column widths are `ColumnWidth::{Chars(n), Fr(weight), Auto}` (a
column's minimum is `min_chars`), resolved from the body font's measured mean
advance, so tables follow font size; a column that sets none uses
`column_w`. Apps pass no pixel sizes for layout.

## 10. Dialogs

- Built only from `DialogSpec` / `MessageDialog`. Fields use `text_field`,
  `password_field` and `check_field`, and results come from `DialogResult`.
  No app widget mirrors a dialog field into shared state.
- Width: `dialog_narrow` for messages and confirmations, `dialog_normal`
  for forms, properties and help, `dialog_wide` for lists (conflicts,
  previews). The height follows the content.
- Anatomy: padding `lg`, body column gap `sm`, body ↔ button row `lg`. The
  title goes in the xdg title (the compositor shows it in tabbed layouts)
  and is not repeated in the body.
- **Button order** (`ButtonRole`, implemented in `DialogState::build`):
  `Secondary` buttons on the left, a flexible gap, then `Cancel`, then
  `Primary` on the far right. Enter = primary, Esc = cancel.
- The primary label is the action ("Delete 3 files", "Install 12
  packages", "Apply"), never "OK" or "Yes". The cancel label is "Cancel",
  or "Close" when nothing is pending. "Close" is always `ButtonRole::Cancel`.
- The primary button is `TextRole::Strong` **(to add)**. A destructive
  primary (`ButtonRole::Destructive` **(to add)**) has its label in `urgent`,
  and the initial focus goes to Cancel, so Enter never destroys by accident.
- Confirmation of a destructive action lists exactly what changes, one
  `MessageDialog::change` line per effect, and states irreversibility in
  the summary.

## 11. Empty, error and loading states

All three are one widget, `Placeholder` **(to add)**, centred in the view
that has no content:

| State | Headline (`Heading`) | Detail (`Body`, `muted`) | Action |
|---|---|---|---|
| empty | what is absent: "No packages to update" | why or what fills it: "The system is up to date." | optional `Button` ("Refresh") |
| no results | "No matches for “query”" | "Check the spelling or clear the filter." | "Clear filter" |
| error | what failed: "Cannot read /mnt/data" | why and what to do, one line each | "Retry" and/or the remedy |
| loading | — | "Reading packages…" (`muted`), with `Progress` indeterminate below if it may take > 1 s | "Cancel" when cancellable |

- Show loading only after 150 ms (via `Waker::send_after`), so fast loads
  never flash.
- Errors that do not empty the view go in an inline `Banner` **(to add)**
  above the content (`urgent`/`warning` tone, message and action). For
  transient outcomes use the `StatusBar` message. Modal error dialogs are
  only for failures that block the next step.

## 12. Iconography

- Icons come from the freedesktop icon theme (`appearance.icon_theme`,
  `rot_desktop::icons::lookup` via `rot_ui::set_icon_resolver`). Rot ships
  no icon font and draws no ad-hoc glyphs. The few drawn marks (check,
  radio dot, disclosure and sort triangles, combo and spin arrows, ×) live
  in rot-ui and are shared: one check-mark path, used by `Checkbox` and
  `MenuPanel` **(to dedupe)**.
- Sizes: `icon_sm` (16) inline, in rows, menus and toolbars; `icon_md` (24)
  in rows at comfortable density; `icon_lg` (48) in icon grids and the
  launcher grid; `icon_xl` (64) in placeholders and About. Never scale a
  16 px icon up. Request the size, and the resolver picks the theme's file.
- Symbolic (`-symbolic`) icons are tinted with the text tone (`Painter::image`
  tint). Full-colour icons are never tinted.
- An icon never stands alone without a text alternative: a tooltip
  (`ToolItem::tooltip`) or a visible label, plus the accessible name. When no
  icon resolves, the label shows (`Toolbar` already does this).
- Raster drawing goes through `Painter::image` and `rot_ui::Image` only
  (no per-pixel `fill` loops, no second PNG loader).

## 13. Keyboard

Shared commands and their default chords are `rot_ui::STANDARD_KEYS`. Every
app binds through `rot_ui::bind_keys(ui, &cfg.keys, APP_KEYS)`, so each chord
is rebindable in `[keys]` of `<app>.toml`, and problems go to the status bar.

| Chord | Command |
|---|---|
| Super+… | compositor only; apps never bind Super |
| Ctrl+Q / Ctrl+W | `quit` / `close` |
| Ctrl+, | `preferences` |
| F1 / F2 / F5 | `help` / `rename` / `refresh` |
| Ctrl+F | `find`: focus the view's `SearchField` |
| Ctrl+C/X/V, Ctrl+Z, Ctrl+Shift+Z / Ctrl+Y, Ctrl+A | editing (focus-scoped) |
| Ctrl+PageUp / Ctrl+PageDown (Ctrl+Tab / Ctrl+Shift+Tab) | previous / next page of a `Tabs` or `SidebarStack` |
| Alt+Left / Alt+Right / Alt+Up | back / forward / parent (navigating apps) |
| Ctrl+L | location field (Explorer) |
| Esc | cancel one level: close the popup, clear the search, leave edit mode, dismiss the dialog |
| Enter / Space | activate / toggle |
| F10, Alt+letter | menu bar; `&` mnemonics on every menu and dialog label |
| Menu, Shift+F10 | context menu |

- Command ids are `snake_case`, with `.` for parameterized families
  (`sort.asc`, `tab.logs`, `interval.5`). Kebab case (`prev-category`) is not
  used.
- No global chord shadows a focused widget's own key. ComboBox owns
  Alt+Down/F4 and text fields own Ctrl+Left/Right. A conflict is a bug.
- Every pointer action has a keyboard path. Every command in a toolbar or
  context menu is also in the menu bar, where its chord is shown.

## 14. Wording

- **Sentence case** everywhere: menu items ("Select all", "Open terminal
  here", "Move to Trash", where Trash is a proper noun), buttons, titles,
  column headers and tabs. Mnemonics stay (`"Select &all"`).
- **Labels** are nouns for things ("Refresh interval") and verbs for
  actions ("Install selected"). An ellipsis (…, U+2026) means the command
  asks for more input before acting ("Rename…", "Empty Trash…").
- **Messages**: say what happened, why and what to do, in one or two lines
  (ARCHITECTURE "Errors").
  - In the GUI, start with a capital and end with a period:
    "Cannot read /mnt/data: permission denied. Choose another folder or check
    its permissions." Write "Cannot", never "Could not", "Failed to" or
    "Error:".
  - In library error context (anyhow chains), use lowercase with no final
    period: "cannot run journalctl: …". The caller adds the prefix.
  - Success is quiet and past tense: "Bookmarked ~/src." Counts go through
    `fmt::count`: "3 files", "1 file".
- **Units and numbers** always come from `rot_core::fmt` (bytes in IEC:
  "4.2 GiB"; durations; local dates "2026-12-09 14:03").
- Use the user's words: "folder" not "directory" in the GUI, "Trash" not
  "wastebasket", "package" not "pkg". Name Arch tools exactly (pacman,
  systemd).
- Never blame the user, never use exclamation marks, never say "please",
  "oops" or "successfully".
- Placeholders: an example or the scope ("Filter by name, user, command or
  pid"), never an instruction that disappears when typing starts.

## 15. Command-line style guide

Applies to `rot`, `rot-install`, `rot-wm` subcommands, `rot-shell msg`, the
GUI apps' argument handling, and `ci/rot-dev.py`.

### Streams and layout

- **stdout carries results; stderr carries everything else**: progress,
  previews, prompts, warnings and errors. Piping stdout must give only the
  answer.
- Human output is plain text, at most 100 columns, with no decoration
  (boxes, emoji, banners). A blank line separates groups, and a group may start
  with a title line in sentence case and no punctuation.
- Key/value facts are aligned with the key padded to the widest key in the
  group, plus two spaces:

  ```
  Release   Rot 2026.12
  Kernel    6.12.4-arch1-1
  Services  no failed units
  ```

- **Tables** go through one helper, `rot_core::fmt::Table`. It
  measures widths from the content (by display width), separates columns with
  two spaces, right-aligns numeric columns, and elides only the last column
  with "…" to the terminal width when stdout is a TTY (never when piped).
  A header row in sentence case is printed when the table has three or more
  columns. Empty tables print a one-line sentence ("No snapshots.") instead.
- Lists of findings use a fixed-width lowercase severity tag:
  `error`, `warning`, `notice` and `ok`, then the subject, then the message.
  Remedies are indented under it:

  ```
  error    pacman-lock   /var/lib/pacman/db.lck exists, but no pacman runs
           fix: rot repair pacman-lock
  ```

### Colour

- Optional and never required to understand output. Colour is used only
  when stdout (or stderr, for messages on it) is a TTY, `NO_COLOR` is unset
  and `TERM` is not `dumb`.
- Only the severity tag is coloured, with the terminal's ANSI palette (which
  Rot themes): `error` red (1), `warning` yellow (3), `ok` green (2). Bold
  is for headers only. There is no accent colour in terminals. The
  installer TUI uses reverse video for selection and bold for focus on the
  Linux console (whose Rot palette is a grey ramp), and the accent
  (true-colour `#d8a0b4` or 256-colour 175) only for the focused frame
  under a graphical terminal.

### `--json`

- Every command that prints data accepts `--json` (global in `rot`). It
  writes one JSON document to stdout, pretty-printed and terminated by a
  newline, and nothing else to stdout.
- Keys are `snake_case`. Enum values are `kebab-case` strings. Sizes are
  integers in bytes (`size_bytes`), times are integers in Unix seconds
  (`*_at`) or RFC 3339 strings (`*_time`), and durations are integer seconds
  (`*_secs`). Absent values are omitted or `null`, never `""`.
- Collections are top-level arrays. An object is used only for one entity
  or a summary. Adding fields is compatible. Renaming or removing one is a
  breaking change, recorded in the `rot` changelog.
- Errors are never JSON on stdout: the error goes to stderr in the normal
  format and the exit status says what happened. Long-running commands with
  `--json` emit JSON Lines events (`{"event":"step","n":3,"of":12,"what":"…"}`)
  on stdout only when documented, as `rot-install --log` does for its log
  file.

### Progress

- A step list: `[3/12] Installing the boot loader` on stderr, one line
  per step. Live single-line rewriting (`\r`) is used only when stderr is a
  TTY. There are no spinners when piped. Programs Rot runs (pacman,
  pacstrap) print their own progress unchanged.
- Before running a command for the user, print it: `Running: pacman -Syu`
  (stderr), exactly as it will run (`Step::display`).

### Confirmation, `--yes`, `--dry-run`

- Anything that changes the system previews first (steps or the change list)
  and then asks `Proceed? [y/N]` on stderr. The default is no. Only `y` and
  `yes` mean yes.
- `-y` / `--yes` answers in advance, in every tool that asks (`rot` and
  `rot-install`).
- No terminal on stdin and no `--yes` is a usage error (exit 2): "refusing
  without a terminal; pass --yes to proceed".
- Irreversible data loss (erasing a disk, removing an installation) needs
  the typed confirmation word, even with `--yes` on a terminal. Unattended
  runs need `--yes` plus a config that names the target by stable id.
- `--dry-run` prints the full preview and ends with exactly one line on
  stderr: `Dry run: nothing was changed.` A decline prints
  `Nothing was changed.`

### Exit codes

| Code | Meaning |
|---|---|
| 0 | success (including "nothing to do") |
| 1 | the operation failed (a command, I/O or network failure) |
| 2 | usage error, invalid configuration, refused without a terminal, or a diagnosed problem (`rot doctor` found errors, `check-config` found an invalid file) |
| 130 | interrupted (Ctrl+C) |

Every Rot binary follows this table, including `rot-install` and
`rot-wm check-config`.

### Error format

```
rot: cannot read /etc/rot/rot.toml: permission denied
rot: hint: run it as root or fix the file's permissions
```

- One line: `<program>: <what failed>: <cause chain>` (`{e:#}`), lowercase
  after the prefix, with no trailing period. An optional second line
  `<program>: hint: …` says what to do. Never a stack trace or debug
  output (`{e:?}`).
- Usage errors print the error line and then
  `Try '<program> --help' for more information.` They do not dump the whole
  usage text.
- Warnings that do not stop the command: `<program>: warning: …`.

### Help text

- clap (Rust) or argparse (rot-dev) generates help from doc comments. The
  `about` line is a verb phrase in sentence case without a period ("Manage
  a Rot system").
- Each option's help is one sentence fragment that says what it does, with
  the default in brackets when it has one. Value names are `UPPER_CASE`
  (`--receipt FILE`). Examples go in `after_help` under `Examples:`, one
  per line, each runnable as written.
- `rot manpage` and `rot completions` exist for `rot`. Other tools ship
  `--help` that matches their man page.
