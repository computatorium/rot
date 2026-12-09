# Rot Reader (`apps/rot-reader`)

Document viewer on MuPDF: PDF, EPUB, MOBI, FB2, XPS, CBZ/CBR(zip only),
SVG, single images. Parity: Evince / Papers / Okular reading features.
Uses: `Ui::set_title`/`set_fullscreen`/`inhibit_idle`, `Layout::overlay()`,
`SplitPane`, `Tabs` (closable), `FindBar`, `Canvas` + `CanvasDelegate` on
`rot_ui::Zoom` (from Image), `FileDialog`, drop target, `IconGrid` +
`TableModel::thumbnail`; `rot_base::Lru`, `rot_core::watch`,
`rot_desktop::launch::open_uri`.

## Features

- Open file / recent / drop / CLI `rot-reader FILE [--page N]`; one
  document per tab with Ctrl+W closing a tab.
- Password-protected PDFs: password dialog (`DialogSpec::password_field`),
  three attempts, the secret is wiped after use (`rot_ui::wipe`).
- Layout: continuous (default) or single page, one or two pages side by
  side (odd pages right for books: `reader.dual_first_single`), rotate
  ±90°, zoom: fit width, fit page, 100 %, free (Ctrl+wheel, Ctrl+=/−),
  remembered per document.
- Reflowable documents (EPUB, MOBI, FB2): `fz_layout_document` to the
  page size and font size (`reader.reflow_em`, View › Text size ±);
  position kept as a location (chapter, page-in-chapter) across relayout.
- Navigation: page entry in the toolbar (`SpinBox` + "of N"), PageUp/
  PageDown/Space, Home/End, back/forward history (Alt+Left/Right) for
  link jumps, outline sidebar (`Tree` from `fz_load_outline`), thumbnail
  sidebar (`IconGrid` with page thumbnails rendered on a worker),
  bookmarks per document (Ctrl+D, sidebar list).
- Links: internal links jump; external URIs open through
  `rot_desktop::launch::open_uri` after the status bar shows the target
  on hover.
- Search (FindBar, no replace): `fz_search_page` per page on a worker,
  results highlighted (all, current stronger), next/previous, match
  count, case-insensitive by default (MuPDF search is; whole word filter
  applied on the stext).
- Text selection by drag (structured text, `fz_new_stext_page` +
  `fz_copy_selection`), Ctrl+C copies, double/triple click word/line,
  primary selection set.
- Properties dialog: title, author, subject, keywords, creator,
  producer, created/modified, format, pages, page size, encryption.
- Presentation mode (F5): fullscreen single page fit, black background,
  click/Space/arrows advance, Esc leaves; idle inhibited.
- Night mode (invert lightness, `fz_invert_pixmap_luminance`) and
  "paper follows theme" toggle.
- Print: File › Print opens a page-range dialog and runs `lp` (CUPS)
  with `-P range -o number-up=..`; disabled with an explanation when `lp`
  is absent.
- Reload on change (`rot_core::watch` on the file's folder), keeps page.
- Annotations and form fields are rendered (MuPDF draws them);
  creating/editing them is the `reader-annotate` gap; digital signature
  verification is the `reader-signatures` gap.

## Crate layout

```
src/main.rs       argv, run()
src/config.rs     SCHEMA (data/reader.schema.toml), semantics()
src/app.rs        Reader: tabs of DocView, menus, sidebars, dialogs
src/engine.rs     the only module touching `mupdf`: one Engine thread per document owning the
                  fz_context/Document (MuPDF objects are !Send); requests over a channel:
                  Render{page, scale, rotation, invert} → Image, Text{page} → stext, Search,
                  Outline, Links, Meta, Layout{w,h,em}; responses via Waker::send
src/view.rs       DocView: impl CanvasDelegate on `rot_ui::Zoom` (fit width/page, steps, zoom
                  around the pointer) — page rectangles for the current layout
                  (continuous/dual), visible-page set, tile cache keyed (page, scale_bucket,
                  rotation, invert) in a `rot_base::Lru` by bytes (`reader.cache_mb`), paints cached tiles
                  and a page-coloured placeholder until a render arrives; selection and search
                  highlights; link hit-testing; cursor (text/pointer)
src/outline.rs    TreeData from the outline
src/state.rs      per-document state keyed by file hash (sha256 of first 1 MiB + size):
                  page/location, zoom, layout, bookmarks; ~/.local/state/rot/reader/docs.toml (LRU 500)
src/print.rs      lp argv (`Cmd`)
```

## Widgets

Root column: `MenuBar` · `Toolbar` (open, sidebar, prev/next page,
`SpinBox` page, zoom `ComboBox` [Fit width, Fit page, 50…400 %], find) ·
`Tabs` of documents, each page = `SplitPane`(sidebar `Tabs`[Outline
`Tree`, Thumbnails `IconGrid`, Bookmarks `List`] | column(`Canvas`(DocView)
· `FindBar`)) · `StatusBar` fields `page`, `zoom`, hovered link target.
Presentation uses `Layout::overlay()` for the page-number `Label`.

## Configuration (`data/reader.schema.toml`)

The keys and defaults below go into the schema file. Give each key its type,
its range or choices (as the comments say), a label, help text and a group.
Each `[keys]` line becomes a `[[command]]` with that default chord. Several
chords are written `A|B`, and `""` unbinds a standard command.

```toml
schema = 1
[reader]
layout = "continuous"      # continuous | single
dual = false
dual_first_single = true
zoom = "fit-width"         # fit-width | fit-page | <percent as number in string, e.g. "100">
sidebar = true
night = false
reflow_em = 11.0           # EPUB/FB2/MOBI font size in points
cache_mb = 256
restore_position = true
[keys]
# open="Ctrl+O" next_page="PageDown|Space" previous_page="PageUp" first_page="Home" last_page="End"
# goto_page="Ctrl+L" zoom_in="Ctrl+=" zoom_out="Ctrl+-" fit_width="w" fit_page="z" back="Alt+Left"
# forward="Alt+Right" rotate_left="Ctrl+Left" rotate_right="Ctrl+Right" sidebar="F9"
# presentation="F5" fullscreen="F11" night="Ctrl+I" bookmark="Ctrl+D" properties="Alt+Enter"
# print="Ctrl+P" reload="Ctrl+R" dual="d" continuous="c"
```

`refresh` is unbound (`refresh = ""`); F5 is `presentation`.

## Data, state, errors

- The Engine thread is the single owner of MuPDF state; UI never blocks
  on it. Renders are cancelled by generation number when zoom/scroll
  moves on (stale responses dropped).
- Errors: damaged files are opened with MuPDF's repair and a status note;
  unsupported/corrupt → tab shows a centered message with the MuPDF
  error; a page that fails renders as a page-sized frame with the error.

## Dependencies

Crates: `mupdf` (mupdf-rs; vendored MuPDF build, pinned version),
`sha2`. License: MuPDF is AGPL-3.0, so the `rot-reader` package is
`license=(AGPL-3.0-or-later)` (GPLv3 §13 permits the combination); say so
in the PKGBUILD comment. `makedepends`: `clang` (bindgen), `python`
(MuPDF build scripts). Arch `depends`: base set only (static MuPDF);
`optdepends`: `cups: printing (lp)`, `orca`.

## Packaging and catalog

Desktop file `Exec=rot-reader %F`, `Categories=Office;Viewer;`,
`MimeType=application/pdf;application/epub+zip;application/x-mobipocket-ebook;application/x-fictionbook+xml;application/oxps;application/vnd.ms-xpsdocument;application/vnd.comicbook+zip;application/x-cbz;`.
Default for these in `rot-mimeapps.list`. Append `"rot-reader"` to `rot-apps`.

## Build order and commits

1. Engine thread, single-document Canvas view (continuous, fit width,
   tiles, cache), page navigation, zoom. Commit "rot-reader: engine and page view".
2. Outline, thumbnails, bookmarks, state restore, password, properties,
   reflowable layout. Commit "rot-reader: navigation and reflow".
3. Search, text selection/copy, links + history. Commit "rot-reader: search, selection, links".
4. Dual pages, rotation, night mode, presentation, print, reload, tabs.
   Commit "rot-reader: modes, print, tabs".
5. Packaging, catalog, ARCHITECTURE. Commit "rot-reader: package".
