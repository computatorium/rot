# Rot Fonts (`apps/rot-fonts`)

Font manager and character map. Parity: Font Manager (browse, preview,
compare, install, enable/disable) + GNOME Characters / gucharmap (glyph
grid, search by name, copy). Uses: `SplitPane`, `Table`, `Canvas` (glyph grid), `FileDialog`, drop
target; `rot_core::watch`, rot-text font enumeration (`TextSystem::families`,
`add_font_file`, `reload_fonts`, `features`), `rot_desktop::trash`.

## Features

- Families: sidebar `Table` of installed families (name, styles count,
  source: system/user), filter (Ctrl+F), categories `ComboBox` (All,
  User, Monospace, Serif, Sans, Script/Display, Disabled) from OS/2 and
  post tables (monospace from `post.isFixedPitch`; serif/sans from OS/2
  `sFamilyClass`/panose when present, else "Other").
- Preview pane: sample text `TextInput` (default pangram per script of
  the locale), size `Slider` 8–144 with `SpinBox`, style `ComboBox` (faces
  of the family), modes: Waterfall (sizes 8…72), Paragraph (lorem in the
  family's best-covered script), Single (user text). Uses rot-text
  `TextStyle::family/weight/italic`.
- Details tab: per face: full name, PostScript name, version, designer,
  vendor, license text + URL (name table), file path(s), format, glyph
  count, supported scripts/Unicode blocks (cmap coverage), OpenType
  features list (GSUB/GPOS feature tags) with toggles applied to the
  preview (rot-text `features`).
- Characters tab (character map) for the selected face: `Canvas` glyph
  grid of the face's cmap (virtualized; cells at `fonts.cell_px`), block
  `ComboBox` to jump, search by name/code point (`U+00E9`, `e acute`,
  literal char) via `unicode_names2`; selected glyph detail: big glyph,
  name, code point, UTF-8 bytes, HTML entity; Enter/double click
  appends to a "Copy buffer" `TextInput`, Copy (Ctrl+C) copies the
  buffer or the selected char.
- Compare (F8): pin several family/style/size combos into a list, each
  row renders the same sample.
- Install: File › Install fonts (FileDialog, multi; `.ttf .otf .ttc
  .otc`; web fonts `.woff/.woff2` are refused with that reason) or drop
  files: preview the file first (rot-text `add_font_file`), then copy to `~/.local/share/fonts/
  <Family>/`, run `fc-cache -f ~/.local/share/fonts` on a worker, rot-text
  `reload_fonts`. Remove (user fonts only, confirm, move to Trash through `rot_desktop::trash`).
  System fonts: "Installed by package <pkg>" (`pacman -Qo path`), with a
  Software cross-link (`rot-software --search <pkg>` via launch).
- Enable/disable (user scope): writes `~/.config/fontconfig/conf.d/
  70-rot-fonts.conf` with `<selectfont><rejectfont><glob>` entries for
  disabled families' files (whole file regenerated atomically from
  `fonts.toml` `disabled`), then `fc-cache`. Disabled families stay
  listed under Disabled.
- Live updates: `rot_core::watch` on font directories (user + `/usr/share/fonts`)
  refreshes the list after pacman installs.

Allowed gaps: `fonts-google` (online catalogs), `fonts-variable-axes`
(sliders for variable axes; named instances are listed as styles).

## Crate layout

```
src/main.rs     argv: [FONT_FILE] (preview + install offer) | --help
src/config.rs   SCHEMA (data/fonts.schema.toml), semantics()
src/catalog.rs  families from rot-text TextSystem::families + per-face metadata (ttf-parser), cached by
                (path, mtime) in ~/.local/state/rot/fonts/faces.json
src/meta.rs     name/OS2/post/cmap/feature parsing with ttf-parser (pure, fixture tests)
src/charmap.rs  CanvasDelegate for the glyph grid; block ranges from unicode-blocks crate
src/install.rs  copy, fc-cache, remove, pacman -Qo; fontconfig reject file (pure text, tested)
src/app.rs      Fonts: views, commands, dialogs
```

## Widgets

`MenuBar` · `Toolbar` (install, filter `ComboBox`, search) ·
`SplitPane`(families `Table` | `Tabs`[Preview, Details, Characters]) ·
`StatusBar` (family count, fc-cache progress via `set_progress`). Preview
rows are `Label`s with per-instance `LookOverride` font family set from
rot-text (one canonical way: `LookOverride::font(TextStyle)`).

## Configuration (`data/fonts.schema.toml`)

The keys and defaults below go into the schema file. Give each key its type,
its range or choices (as the comments say), a label, help text and a group.
Each `[keys]` line becomes a `[[command]]` with that default chord. Several
chords are written `A|B`, and `""` unbinds a standard command.

```toml
schema = 1
[fonts]
sample = ""            # "" = pangram for the locale's script
size = 24
mode = "waterfall"     # waterfall | paragraph | single
cell_px = 48           # character map cell size
disabled = []          # family names rejected through fontconfig (written by the app)
[keys]
# install="Ctrl+O" remove="Delete" compare="F8" "tab.preview"="Ctrl+1" "tab.details"="Ctrl+2"
# "tab.characters"="Ctrl+3" toggle_enabled="Ctrl+E"
```

## Data, state, errors

- Fontconfig is the source of truth for installed fonts; the app adds
  only user files and one conf file it owns.
- Errors: fc-cache failure → status bar with stderr's first line; copy
  into an existing name → confirm overwrite naming the file; unreadable
  font → listed under "Problems" in the status bar with path and parser
  error.

## Dependencies

Crates: `ttf-parser`, `unicode_names2`, `unicode-blocks`. Tools:
`fc-cache` (fontconfig), `pacman`. Arch `depends`: base set + `fontconfig`,
`pacman`.

## Packaging and catalog

Desktop file `Exec=rot-fonts %F`, `Categories=Utility;`, `MimeType=font/ttf;
font/otf;font/collection;application/x-font-ttf;application/x-font-otf;`.
Append `"rot-fonts"` to `rot-apps`. Default for font types in `rot-mimeapps.list`.

## Build order and commits

1. Catalog + metadata + families list + preview modes. Commit "rot-fonts: browse and preview".
2. Details tab and features; character map with search and copy buffer.
   Commit "rot-fonts: details and character map".
3. Install/remove, enable/disable, compare, watch. Commit "rot-fonts: manage".
4. Packaging, catalog, ARCHITECTURE. Commit "rot-fonts: package".
