# Rot Color (`apps/rot-color`)

Colour picker, converter and palette keeper. Parity: GNOME Color Picker
(Eyedropper) / gpick / KColorChooser. Uses: `SplitPane`, `ColorPicker`/`ColorButton`, `FileDialog`, `Table` +
`TableModel::thumbnail` (swatches); `rot_theme::Rgba` colour spaces.

## Features

- Pick from screen (Ctrl+P; `rot-color pick` CLI prints the colour and
  exits): runs `slurp -p` (the window stays open; any point on any
  output can be picked, the window included), then `grim -g "X,Y 1x1"
  -t ppm -` returns the pixel (binary P6, 8-bit). Esc in slurp (exit 1)
  cancels with no change.
- Editor: `ColorPicker` (saturation/value square, hue strip, alpha
  strip, hex field, numeric fields) for the current colour.
- Formats panel: HEX (`#rrggbb[aa]`), `rgb()`, `hsl()`, `hsv`,
  `oklch()`, `lab()`, CMYK (naive, labelled so), nearest CSS named
  colour with ΔE (OKLab distance); each row a `Label` + Copy `Button`;
  click on the value copies; the preferred format (`color.format`) is
  what Ctrl+C copies. Paste (Ctrl+V) parses any of these forms (`rot_theme::Rgba`
  `Rgba::parse_css`).
- History: last `color.history` picks/edits as a swatch strip
  (`IconGrid` with solid-colour thumbnails), click restores.
- Palettes: sidebar list of palettes stored as GIMP `.gpl` files in
  `~/.local/share/rot/color/palettes/` (the standard interchange format,
  read by GIMP/Inkscape/Krita); add current colour (Ctrl+D) with a name,
  rename (F2), reorder (Alt+Left/Right), delete swatch/palette (confirm);
  import `.gpl` (Adobe `.ase` is the `color-ase` gap), export as `.gpl`,
  CSS custom properties (`--name: #hex;`) or a JSON array.
- Theme palette: a read-only palette "Rot theme" listing the current
  `rot_theme::Tokens` roles (name → colour), so theme colours can be
  copied exactly.
- Derived colours: tints/shades (10 steps in OKLCH lightness),
  harmonies (complementary, analogous ±30°, triadic, tetradic) as swatch
  rows; click makes one current.
- Contrast checker: foreground = current, background = a `ColorButton`;
  WCAG 2 ratio, AA/AAA for normal/large text pass/fail (`Tone::Success`/
  `Urgent`), and a sample `Label` with both colours (instance
  `LookOverride`).

## Crate layout

```
src/main.rs      argv: [COLOR] | pick [--format F] | --help
src/config.rs    SCHEMA (data/color.schema.toml), semantics()
src/pick.rs      slurp/grim via Cmd, P6 parse (pure, tested)
src/formats.rs   format rows built on `rot_theme::Rgba` conversions; CSS names table (148 entries) + nearest
src/gpl.rs       GIMP palette read/write (pure, tested on fixtures)
src/palettes.rs  palette files: list/load/save (atomic)/delete; history in state.toml (bounded)
src/derive.rs    tints, shades, harmonies (OKLCH)
src/app.rs       ColorApp: layout, commands, dialogs
```

## Widgets

`MenuBar` · `Toolbar` (pick, copy, paste, add to palette) ·
`SplitPane`(palettes `List` | column(`ColorPicker` · formats `Container`
grid(3) of `Label`/`Label`/`Button` · `Tabs`[Palette `IconGrid`, Derived
(rows of `IconGrid`), Contrast (`ColorButton`, `Label`s)] · history
`IconGrid`)) · `StatusBar`. Swatch images: `Image::from_rgba` of a solid
24×24 (logical, made at the window scale) square with a 1 px separator
edge, served by `TableModel::thumbnail`.

## Configuration (`data/color.schema.toml`)

The keys and defaults below go into the schema file. Give each key its type,
its range or choices (as the comments say), a label, help text and a group.
Each `[keys]` line becomes a `[[command]]` with that default chord. Several
chords are written `A|B`, and `""` unbinds a standard command.

```toml
schema = 1
[color]
format = "hex"          # hex | rgb | hsl | hsv | oklch | lab
uppercase_hex = false
alpha = true            # show and copy alpha when it is not 1
history = 50
[keys]
# pick="Ctrl+P" copy_color="Ctrl+Shift+C" paste_color="Ctrl+Shift+V" add_to_palette="Ctrl+D"
# new_palette="Ctrl+N" export="Ctrl+E" import="Ctrl+I"
```

(`copy`/`paste` stay the standard focused text commands; the colour
versions have their own names so text fields keep Ctrl+C/V.)

## Data, state, errors

- Current colour = one `Rgba` (straight alpha, f32 components) owned by
  the app; every widget is updated from it after a change (no widget is
  the source of truth).
- Errors: `slurp`/`grim` missing → Pick disabled with tooltip "Install
  grim and slurp"; compositor without screencopy → status bar shows
  grim's error line; malformed `.gpl` → status names file and line.

## Dependencies

Crates: none beyond the base set (colour maths in `rot_theme::Rgba`, GPL parsing local).
Tools: `slurp`, `grim`. Arch `depends`: base set + `grim`, `slurp`.

## Packaging and catalog

Desktop file `Exec=rot-color`, `Categories=Graphics;Utility;`,
`Keywords=color;colour;picker;eyedropper;palette;contrast;`. Append
`"rot-color"` to `rot-apps`.

## Build order and commits

1. Model, ColorPicker editor, formats, copy/paste, CLI `pick`. Commit
   "rot-color: picker and formats".
2. History, palettes (.gpl), theme palette, import/export. Commit
   "rot-color: palettes".
3. Derived colours, contrast checker, preferences. Commit "rot-color: derive and contrast".
4. Packaging, catalog, ARCHITECTURE. Commit "rot-color: package".
