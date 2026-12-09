# Rot Image (`apps/rot-image`)

Image viewer with basic edits and a scriptable CLI. Parity: Gwenview /
gThumb / nomacs viewing; the simple edits of Gwenview (rotate, flip,
crop, resize). Pinta/KolourPaint painting is out of scope (`image-paint`
gap). Uses: `Ui::set_title`/`set_fullscreen`/`inhibit_idle`, `Layout::overlay()`,
`SplitPane`, `ImageView` on `rot_ui::Zoom` (extracted by this package),
`FileDialog`, drop target, `IconGrid` + `TableModel::thumbnail`; `rot-codec`
(`photo`, `heif`, `jxl`), `rot_core::watch`, `rot_desktop::{thumbs, trash,
launch}`.

## Features

- Open a file (its folder becomes the browsing set, sorted by name,
  date or size, natural order), a folder, or many files; CLI and drop.
- Navigation: next/previous (Right/Left, Space/Backspace, wheel with
  Ctrl off), first/last (Home/End), random; preload next and previous
  on a worker; folder watch adds/removes files live.
- View: fit window (default), fit width, 100 % (`1`), zoom in/out
  (Ctrl+wheel at pointer, `+`/`-`), pan by drag or arrows when zoomed,
  transparency checkerboard, background follows the theme.
- Animated GIF, APNG and WebP play (frame timer via `Waker::send_after`),
  pause/step with `.`.
- Filmstrip (bottom, toggle `F4`) and browser mode (Enter/Esc switches
  between the thumbnail grid and the single view); thumbnails from the
  freedesktop cache (`rot_desktop::thumbs`), generated on a worker pool of 2.
- Info side panel (`F9`): file name, size, dimensions, type, modified,
  and EXIF (camera, lens, exposure, aperture, ISO, focal length, date
  taken, GPS as text with an "Open in map" link through `rot_desktop::launch::open_uri`
  `geo:` → falls back to an OpenStreetMap https URL).
- EXIF orientation applied on display; embedded ICC profiles converted to
  sRGB (lcms2).
- Fullscreen (F11, double click) and slideshow (F5 toggles; interval
  `image.slideshow_secs`), idle inhibited during slideshow.
- Edits: rotate 90° left/right, flip H/V, crop (ImageView crop mode with
  a selection rectangle and ratio presets free/1:1/4:3/3:2/16:9), resize
  (dialog: width/height `SpinBox`, keep ratio `Checkbox`, Lanczos3).
  Edits stack in an undo list; Save overwrites after confirm, Save As
  picks the format by extension; JPEG quality `image.jpeg_quality`.
  Lossless JPEG rotate/flip through `jpegtran -copy all -perfect`
  when only rotations/flips were done (else re-encode, said in the
  confirm dialog).
- File actions: copy image to clipboard (`image/png` via `ClipData`), copy
  path, open with (default app via `rot_desktop::launch`), Show in
  Explorer, rename (F2), move to Trash (Delete, `rot_desktop::trash`),
  set as wallpaper is a Settings concern (cross-link only when Settings
  grows the page: `image-wallpaper` gap).
- CLI (no window): `rot-image info FILE... [--json]`,
  `rot-image convert IN OUT [--resize WxH|N%] [--rotate 90|180|270]
  [--flip h|v] [--quality N] [--strip]`, `rot-image thumbnail FILE...`
  (fills the cache). Exit codes per conventions.

## Crate layout

```
src/main.rs       argv: view (default) vs subcommands info/convert/thumbnail
src/cli.rs        the subcommands (no rot-ui window)
src/config.rs     SCHEMA (data/image.schema.toml), semantics()
src/app.rs        ImageApp: views, commands, edits, dialogs
src/load.rs       rot_codec::decode on a worker → rot_ui::Image frames; ICC → sRGB and EXIF
                  orientation through rot_codec (no decoder code in the app)
src/meta.rs       rot_codec::exif_fields → sorted (label, value) rows (P1 exposes it; one EXIF reader)
src/folder.rs     FolderSet (TableModel with thumbnail()), sort, natural order, watch
src/edit.rs       EditOp enum, apply on DynamicImage, undo stack, save/encode, jpegtran path
src/thumbs.rs     pool of 2 `spawn_job`s: rot_codec::thumbnail → rot_desktop::thumbs::store; results →
                  rows_changed (the same calls Explorer makes)
```

## Widgets

Root column: `MenuBar` · `Toolbar` (open, prev, next, zoom out/in/fit/100,
rotate left/right, crop, fullscreen) · `SplitPane`(`Container`
`Layout::overlay()`[`ImageView` + overlay `Label` "3 / 120 · 64 %"
anchored bottom-right, shown in fullscreen] | info `Table` 2 columns) ·
filmstrip `IconGrid` (one row height, horizontal) · `StatusBar` fields
`index`, `size`, `zoom`. Browser mode: an `IconGrid` page in a
`Tabs`-less stack (hide/show). Resize: custom dialog. Confirm save:
`MessageDialog::confirm(..).change("Overwrite photo.jpg (re-encoded at quality 90)")`.

## Configuration (`data/image.schema.toml`)

The keys and defaults below go into the schema file. Give each key its type,
its range or choices (as the comments say), a label, help text and a group.
Each `[keys]` line becomes a `[[command]]` with that default chord. Several
chords are written `A|B`, and `""` unbinds a standard command.

```toml
schema = 1
[image]
fit = "window"           # window | width | actual
sort = "name"            # name | modified | size
background = "theme"     # theme | black | checker
smooth_zoom = true
max_megapixels = 200     # larger images are downscaled on load, with a status note
slideshow_secs = 4
jpeg_quality = 90
filmstrip = true
loop = true              # wrap at folder end
[keys]
# next="Right|Space" previous="Left|Backspace" first="Home" last="End" zoom_in="Ctrl+=|="
# zoom_out="Ctrl+-|-" zoom_fit="f" zoom_actual="1" fullscreen="F11" slideshow="F5"
# rotate_left="Ctrl+Left" rotate_right="Ctrl+Right" flip_h="h" flip_v="v" crop="c"
# resize="Ctrl+R" save="Ctrl+S" save_as="Ctrl+Shift+S" trash="Delete" filmstrip="F4" info="F9"
# browse="Escape" open="Ctrl+O" copy_image="Ctrl+C" copy_path="Ctrl+Shift+C"
```

`refresh` (F5) is rebound to `slideshow` here; F5 in the standard list
gets `refresh = ""` in `data/image.toml` (documented).

## Zoom (rot-ui, built by this package)

Move the zoom model out of `ImageView` into a public `rot_ui::Zoom`:
- `Fit::{Window, Width, Actual}`;
- the zoom step table;
- `zoom_by(factor, around)`;
- pan clamping;
- `visible_rect()`.

`ImageView` keeps no zoom code of its own, and Reader's `DocView` uses
the same type. Tests: the existing ImageView zoom tests move to `Zoom`,
plus zoom around a point keeps that point fixed.

## Data, state, errors

- `FolderSet` holds paths and metadata. Decoded images live in a
  `rot_base::Lru` bounded by bytes (`image.cache_mb`), which holds the
  current, next and previous image.
- Errors: undecodable file → `ImageView` empty + centered `Label`
  "Cannot show photo.heic: <decoder message>" and navigation continues.
  Save failures keep the edit stack.

## Dependencies

Crates: `rot-codec` (features `photo`, `heif`, `jxl`), `fast_image_resize`
(resize edits); encoding for Save goes through `rot_codec::encode` (P1 adds
JPEG/PNG/WebP encoders behind `photo`). Arch `depends`:
`libheif`, `lcms2`, `libjpeg-turbo` (jpegtran), `shared-mime-info`, plus the
README base; `optdepends`: `orca`.

## Packaging and catalog

Desktop file `Exec=rot-image %F`, `Categories=Graphics;Viewer;2DGraphics;RasterGraphics;`,
`MimeType=image/png;image/jpeg;image/gif;image/webp;image/bmp;image/tiff;image/svg+xml;image/heif;image/avif;image/jxl;image/x-icon;image/x-tga;image/x-portable-anymap;image/qoi;image/x-exr;image/vnd.radiance;`.
Default for those in `rot-mimeapps.list`. Append `"rot-image"` to `rot-apps`.

## Build order and commits

1. Decode + color + folder set + single view + navigation + CLI `info`.
   Commit "rot-image: viewer core and CLI info".
2. Thumbnails, filmstrip, browser mode, info panel, watch. Commit
   "rot-image: browsing".
3. Fullscreen, slideshow, animation. Commit "rot-image: fullscreen, slideshow, animation".
4. Edits, save, jpegtran, CLI convert/thumbnail, trash. Commit
   "rot-image: edits and CLI".
5. Packaging, catalog, ARCHITECTURE. Commit "rot-image: package".
