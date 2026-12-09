# Application plans

One plan per application that does not exist yet. `clock.md` records
what remains for the existing `apps/rot-clock`. These are build briefs:
`docs/ARCHITECTURE.md` stays the contract. Update it in the same commit
as the code: the Workspace row, Packages row, Status row and Gaps rows.
`docs/plans/wave2.md` sets the order, the lanes and the standing rules
(R1–R8). The plans assume that its phases 1–7 have merged: canonical
paths enforced by clippy, comments describing the current state, the
schema-based configuration, `rot-codec`, and packaging through
`_rot_ui_app`.

Every brief carries the owner's rule: **refactor over patch**. When an
app needs something that a shared crate does badly or twice, fix it in
that crate, so each concern has one implementation. Do not work around
it locally. Say in the commit what was replaced.

## Shared skeleton (copy `apps/rot-clock`)

```
apps/rot-<app>/
  Cargo.toml              bin rot-<app>; [lints] workspace = true; features default = ["accessibility"]
                          → rot-ui/accessibility; rot-ui { default-features = false }, rot-core,
                          rot-desktop, rot-sys, anyhow, serde
  data/<app>.schema.toml  keys, types, defaults, ranges/choices, labels, help, groups, [[command]]s
  data/org.rot.<App>.desktop
  src/main.rs             USAGE; argv via rot_ui::standard::argv (adds --preferences [KEY], --help);
                          exit 2 on bad usage; Config::<C>::start(&SCHEMA, MIGRATIONS) first, then
                          check_display → Ui::new → App::build → run(WindowSpec::toplevel(..))
  src/config.rs           SCHEMA = include_str!("../data/<app>.schema.toml"); `C` is a plain
                          #[derive(Deserialize)] struct (no Default impl, no range checks: the
                          schema does both); only cross-key rules in `fn semantics(&C)`
  src/app.rs              impl rot_ui::App: build(), command(&str), event(), message() for
                          worker results, config_changed(ui, name, ConfigText) → re-parse,
                          re-bind commands, problems → StatusBar
```

### The core API every app uses

- **Tree:**
  - `ui.add(parent, W, Layout)` returns `Id<W>`;
  - change a widget with `ui.update(id, |w| w.set_x(v))`; every setter
    reports whether it changed anything;
  - `ui.get_mut` only for multi-step edits;
  - `ui.set_hidden`, `set_disabled`, `set_name`/`named`.
- **Layout (taffy):**
  - `Layout::column()`/`row()`/`grid_cols([Px(m.form_label_w), Fr(1)])`
    with `Align::Baseline` for forms;
  - `Layout::overlay()` for content over content;
  - spacing only through `Space::{Xs..Xxl}`;
  - sizes from `Metrics` (`control_h`, `sidebar_w`, `form_label_w`,
    `toolbar_h`, `column_w`, …);
  - table columns as `ColumnWidth`, dialogs as `DialogWidth`.
- **Text:**
  - `Label` (`elide(Elide::End|Middle)`, `wrap`, `max_lines`, `Span`s,
    `TextRole`);
  - `TextInput`, `SearchField`, `TextArea` (rope; `Highlighter`,
    `set_marks`, `set_annotations`, `share_buffer`, `zoom`), `FindBar`
    + `Matcher`.
- **Data:**
  - `Table` + `TableModel` (sort, multi-select, cell editing,
    `with_context_menu`, `thumbnail`);
  - `Tree`/`TreeData`, `List`, `IconGrid`, `Breadcrumbs`, `Tabs`
    (`closable`), `SidebarStack`, `SplitPane`.
- **Controls:**
  - `Button` (`ButtonStyle::Compact` in toolbars);
  - `Switch`, `Checkbox`, `RadioGroup`, `Slider` (`marks`), `SpinBox`,
    `ComboBox`;
  - `DateEdit`/`TimeEdit`/`DateGrid`, `ColorButton`/`ColorPicker`,
    `KeyCapture`;
  - `Progress` and `StatusBar` (`set_progress` animates itself).
- **Drawing:**
  - `Canvas` + `CanvasDelegate`;
  - `ImageView` (`Fit`, zoom, crop) on the shared `rot_ui::Zoom`;
  - `Icon::named` through the icon resolver, `Icon::image`;
  - `VideoSurface`;
  - `PointerArea` for raw pointer events (`Event::Pointer`).
- **Time:**
  - `Cx::set_timer` and `Tween` inside widgets (animation only while
    visible; nothing wakes an idle app);
  - `Waker::send_after` for app ticks and debounce.
- **Work off the UI thread:**
  - `Waker::spawn_job(name, job)` for one-shot work;
  - a named thread + `Waker::send` / `send_latest(key, ..)` for streams.
  - Never block `event`, `message` or `config_changed`.
- **Dialogs:**
  - `DialogSpec::{text_field, password_field, check_field, custom}`;
  - `MessageDialog::confirm(..).change(line)` for destructive actions;
  - `open_dialog_tagged` + `take_dialog_tag`;
  - `FileDialog` with `Filter`s;
  - `Ui::update_dialog`, `Ui::close_dialog`.
- **Clipboard and drops:**
  - `Ui::set_clipboard(ClipData)`, `paste_as`;
  - `Ui::accept_drops(id, mimes)` + `Event::Dropped`.
- **Window:**
  - `Ui::set_title`, `set_fullscreen`, `inhibit_idle`, `set_window_state`;
  - `Event::Visible` stops sampling while hidden.
- **Shared services:**
  - `rot_desktop::{launch, mime, trash, thumbs, icons, notify, secrets, abus, audio}`;
  - `rot_core::{fmt, locale, watch, config, schema}`;
  - `rot_codec` for images;
  - `rot_sys::process::Cmd` for every external program (absolute path,
    argv, secrets on stdin; `spawn_lines` for followers);
  - `rot_sys::fsutil::{atomic_write, read_capped, read_bytes_capped}`;
  - caches are `rot_base::Lru` (bounded by bytes).

### Configuration, keys, preferences (one path)

- Configuration lives in the schema file. Its keys are documented there
  and nowhere else: plans list the keys with their defaults, and the
  builder transcribes them into the schema.
- **Commands are `[[command]]` entries** (name, default chord, scope,
  label, menu).
  - Player and editor keys that must not steal typing are
    `scope = "focused"`.
  - `bind_commands` binds them.
  - `standard_menu_bar(MenuSpec { … })` shows the bound chords.
  - The standard commands (quit, close, preferences, help, find,
    refresh, …) come from the `standard` include.
  - An app that gives a standard chord to its own command unbinds the
    standard one in its schema's `[[command]]` override
    (`name = "refresh"`, `chord = ""`).
- Preferences (Ctrl+, or `--preferences [KEY]`) is
  `rot_ui::prefs::preferences_dialog(&SCHEMA, …)`. Never hand-build a
  preferences dialog. A setting that needs a live check (for example a
  probe) is a schema check hook in `config.rs`.
- Non-configuration state (recent files, positions, window size, per
  document state):
  - lives in `~/.local/state/rot/<app>/state.toml`;
  - is written with `atomic_write`;
  - is bounded (`rot_base::Lru` semantics: oldest out).
- Errors:
  - one or two lines: what failed, why, and what to do;
  - no `unwrap`, `expect`, `panic` or indexing outside tests (workspace
    lints).
- Anything you knowingly leave out is a `ROT-GAP(<app>-<topic>)` marker
  plus a Gaps row. Each plan lists its allowed gaps, and nothing else may
  be missing.
- Verification per checkpoint:
  - `cargo build -p rot-<app>`;
  - `cargo clippy -p rot-<app> --all-targets -- -D warnings`;
  - `cargo test -p rot-<app>` (targeted tests on parsers and models,
    plus headless `Ui` tests of the main page).
  - No VM or screenshot loops. VM checks go into wave2 §V1 as new
    numbered steps.

## Packaging (`arch/pkgbuilds/rot/PKGBUILD`)

Per app:
- add the name to the header comment and `pkgname=(..)`;
- add new `makedepends` (for example `clang` for bindgen);
- add the schema render line in `build()`;
- add a `package_rot-<app>()`:

```bash
package_rot-<app>() {
  pkgdesc='Rot <App>: …'
  depends=(gcc-libs glibc fontconfig wayland libxkbcommon rot-data inter-font …)
  optdepends=('orca: screen reader (rot-<app> exports AT-SPI via AccessKit)' …)
  _rot_ui_app rot-<app> <App>
}
```

`build()` and `check()` already cover the whole workspace. Default
handlers for the Rot session are appended to
`arch/defaults/xdg/rot-mimeapps.list`.

## Catalog (`arch/catalog.toml`)

The session core stays in `[[desktop]] id = "rot"`. Apps append their
package to the `rot-apps` group's `rot = [...]` list. Arch packages that
an app needs at runtime are `depends` of its own package, not catalog
entries. `ci/rot-dev.py check-packaging` fails until the PKGBUILD and the
catalog agree.

## Order

Image → Reader (shared `Zoom`, `Canvas` page views, `Lru` image caches);
Editor → Calculate (shared `TextArea` commands); Media (rot-codec covers,
`VideoSurface`); Calendar (builds `rot_core::recur` and `ical`; Clock's
repeats move onto `recur`); Secrets; Fonts; Color. The phases and lanes
are in `wave2.md`.
