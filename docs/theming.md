# Theming

Rot's look comes from a palette, an accent, a handful of build-time packages
and each desktop's own settings mechanism. Nothing is generated at login, no
service runs for it, and switching between light and dark needs neither root
nor a rebuild.

```nix
# /etc/nixos/rot.nix (or rot.json: appearance.theme/palette/accent/mode)
rot.appearance.theme   = "rot";          # or "native": the desktop's own look
rot.appearance.palette = "rot-minimal";  # rot-contrast, or any base16/base24 scheme
rot.appearance.accent  = "palette";      # a named accent (blue, teal, ...) or "#rrggbb"
rot.appearance.mode    = "dark";         # default for new sessions, login screen, boot splash
rot.appearance.fonts   = { ui = "inter"; monospace = "jetbrains-mono"; size = 10; };  # docs/fonts.md
rot.boot.splash        = true;           # Plymouth splash (text boot when false)
```

The same from the command line (builds and stages the next boot like
`rot set`; `--now` switches at once, `--dry-run` only shows the change):

```
rot theme list [--mode dark|light]     rot theme search <term>...
rot theme show                         rot theme set gruvbox --accent orange --mode dark
rot theme dark | light | toggle        (your session only, at once)
rot theme fonts [role]                 rot theme font ui ibm-plex-sans | size 11
```

Fonts, their sizes and how they render on each display are described in
[fonts.md](fonts.md).

## Palettes

A palette is a base16 colour set (base24 for a curated few) in a dark
and/or light variant. Rot ships:

- `rot-minimal` (the default): black, white and gray;
- `rot-contrast`: Rot Minimal with stronger separators, borders and secondary
  text, for low-contrast panels and projectors;
- every scheme of [tinted-theming](https://github.com/tinted-theming/schemes)
  (MIT), pinned in `themes/palettes/schemes.json` with its revision and
  licence. Schemes that are the dark and light variants of one family share
  an id (`gruvbox`, `solarized`, `catppuccin` = mocha/latte, `rose-pine` =
  rose-pine/dawn, ...). Given an original scheme slug, the error names the
  palette and mode to use (`gruvbox-dark-hard` → `gruvbox-hard`, mode dark).

`bash themes/palettes/update.sh <revision>` regenerates the JSON from a
tinted-theming revision. `generate.py` rejects a scheme whose file name and
slug differ, which lacks a colour or a name, has a malformed colour, or whose
declared variant disagrees with its colours.

A palette with only one variant offers only that mode: `rot.appearance.mode`
must match it (the assertion names the palette's mode and similar palettes
of the other mode), `rot theme dark|light` refuses the other mode, and the
other mode's theme directory is a link to the present one, so a stale user
link still shows the palette.

`/etc/rot/palettes.json` lists every palette variant and the named accents
on every Rot system, installer images included:

```json
{ "default": {"palette": "rot-minimal", "accent": "palette"},
  "palettes": [{"id", "scheme", "name", "author", "source", "variant",
                "license", "accent", "colors": {"base00" ... "base0F"}}],
  "accents": [{"id", "name", "color"}],
  "schemes": {"repository", "rev", "license", "licenseFile"},
  "fonts": {"defaults": {"ui", "monospace", "serif", "emoji", "size"},
            "sizes": {"min", "max"},
            "families": [{"id", "name", "family", "category", "package", "note"}]} }
```

An id appears once per variant. `accent` is the palette's own accent.

## Roles

Templates use roles derived from the palette (`themes/palettes/default.nix`):

| Role | base16 | Used for |
|---|---|---|
| `background` | base00 | windows, bars, splash |
| `surface` | base01 | header bars, menus, popovers, fields |
| `selection`, `separator` | base02 | selected rows (the accent when one is chosen), lines |
| `unfocused` | base03 | unfocused borders, outlines |
| `muted` | base04, made readable | secondary text |
| `text` | base05 | text |
| `urgent` / `warning` / `success` | base08 / base0A / base0B | states, with a readable `*Text` |
| `accent` = `focused` | base0D, or the chosen accent | focused borders, active workspace, launcher matches, cursor, GTK/Qt accent |
| `accentText` | | text on the accent: whichever of background/text (else black/white) reads best, at least 4.5:1 where possible |
| `accentFg` | | the accent made readable as text on the background |

Rot's own palettes set every role exactly (gray selection, inverted urgent
states), so Rot Minimal looks as before. The roles also carry the fonts of
`rot.appearance.fonts`: `font`, `monoFont`, `serifFont`, `emojiFont` and
`fontSize` (points).

Terminals take ANSI 0–15 from the palette by the tinted-theming mapping
(0 base00, 1 base08, 2 base0B, 3 base0A, 4 base0D, 5 base0E, 6 base0C,
7 base05, 8 base03, bright colours from base12–base17 when present, else the
normal ones, 15 base07); their cursor is the accent and their selection the
`selection` role where the terminal has those settings. Rot's own palettes
keep the gray console ramp.

GNOME's `accent-color` takes the named accent, or for a palette or hex
accent the nearest of GNOME's nine (slate for grays).

The configuration warns when the accent has less than 3:1 contrast against
the background; `rot doctor` checks text, accent and text-on-accent contrast
of the running system.

## What gets built

All of this is produced at build time for the configured palette and accent:

| Package | Contents |
|---|---|
| `rot-gtk-theme` | GTK themes `Rot` and `Rot-Dark`: adw-gtk3 with only its named colours redefined (GTK 3 and GTK 4 `gtk-4.0/` stylesheets), plus xfwm4, Openbox and Metacity/Marco window decorations. |
| `rot-qt-colors` | KDE colour schemes `RotDark`/`RotLight`, qt5ct/qt6ct colour files `Rot-Dark.conf`/`Rot-Light.conf`, LXQt palettes `Rot-Dark`/`Rot-Light`. |
| `rot-icons` | Icon themes `Rot-Dark` and `Rot-Light` (below). |
| `rot-branding` | Logo mark, wordmark and lockup as SVG (black, white) and PNG exports. |
| `rot-plymouth` | Plymouth themes `rot` (dark) and `rot-light`, in the palette's colours. |

Names do not depend on the palette, so names stored in user settings stay
valid when the palette changes; a palette change is a rebuild.

Desktop profiles render their own small configuration templates (window
manager colours, bar styles, ...) with `themes/lib.nix`, which substitutes
`@token@` placeholders: every role, `@hexRole@` without `#`, `@base00@` ...,
`@ansi0@` ... `@ansi15@`, the names `@gtkTheme@`, `@iconTheme@`,
`@cursorTheme@`, `@kdeColors@`, `@qtColors@`, `@colorScheme@`, the fonts
(`@font@`, `@monoFont@`, `@serifFont@`, `@emojiFont@`, `@fontSize@`), the
sizes that follow the font (`@barHeight@` and `@menuHeight@` in logical
pixels, `@barHeightPt@` in points, `@barHeightPx@` and `@trayIconSizePx@` in
device pixels at the X11 panel's scale), and `@mode@`, `@theme@`,
`@palette@`, `@accentName@`. An unknown placeholder fails the build.

Shared defaults (`modules/appearance`) for every graphical profile:

- the fonts of `rot.appearance.fonts` with DejaVu and, by locale, Noto as
  fallbacks, the fontconfig defaults and rendering by display
  ([fonts.md](fonts.md));
- with the rot theme, the theme packages above (installed by the appearance
  module; desktops add only what their own settings need);
- GTK theme, icon theme, cursor (Adwaita, 24 px), colour scheme, accent and
  fonts as system dconf defaults (`org.gnome.desktop.interface`) and in
  `/etc/xdg/gtk-3.0/settings.ini` and `/etc/xdg/gtk-4.0/settings.ini`;
- outside Plasma and LXQt, Qt applications use the GTK 3 platform theme and
  so follow the GTK theme, icons and fonts;
- the Linux console uses the palette's 16 colours (all profiles, the system
  mode; not with `native`);
- `/etc/rot/appearance.json` and `<generation>/rot/appearance.json` record
  theme, palette, accent, modes and the resolved roles; `rot theme show`,
  `rot get` and `rot doctor` read them.

Each desktop overrides what its own settings system owns: Plasma uses the
KDE colour schemes (through two Look-and-Feel packages, `org.rot.dark` and
`org.rot.light`), LXQt its palettes, Xfce xfconf, and so on.

## Toolkit matrix

`themes/toolkits.nix` holds one row per desktop profile: where each toolkit
reads its theme, how dark/light and the accent reach libadwaita, which Qt
platform theme is used, the cursor, icons, fonts and the terminal.
`modules/appearance` reads the row (Qt platform theme, cursor, the default
font size and families) and asserts at evaluation that every catalog
desktop has a complete row in the fixed vocabularies, that Qt's platform
theme is set in one place only and never to `gtk3` where the desktop brings
its own. It warns when `GTK_THEME` is set (it breaks libadwaita and
dark/light switching) or when `qt.platformTheme`/`qt.style` would replace
Plasma's or LXQt's own integration.

| Desktop | GTK 3 / GTK 4 | libadwaita (portal, accent) | Qt 5 / Qt 6 | Cursor | Terminal colours |
|---|---|---|---|---|---|
| sway, Hyprland | gsettings | GTK portal, nearest named accent | GTK 3 platform theme | Adwaita | foot: palette |
| niri | gsettings | GNOME portal, nearest named accent | GTK 3 platform theme | Adwaita | foot: palette |
| i3, awesome, bspwm, Openbox | XSETTINGS (rot-xsettingsd) | GTK portal, nearest named accent | GTK 3 platform theme | Adwaita | Alacritty: palette |
| GNOME | gsettings (gsd-xsettings for X11 clients) | GNOME portal, nearest named accent | GTK 3 platform theme | Adwaita | GNOME Console: libadwaita style |
| Plasma | kde-gtk-config (Breeze GTK in the colour scheme) | KDE portal, the scheme's exact accent | KDE (kdeglobals) | Breeze | Konsole: Rot Dark/Light profiles |
| Xfce | xfconf xsettings | XApp portal, the GTK theme's exact accent | GTK 3 platform theme | Adwaita | Xfce Terminal: palette (xfconf) |
| MATE | org.mate.interface | GTK portal, nearest named accent | GTK 3 platform theme | Adwaita | MATE Terminal: palette (default profile) |
| Cinnamon | org.cinnamon.desktop.interface | XApp portal, the GTK theme's exact accent | GTK 3 platform theme | Adwaita | GNOME Terminal: palette (default profile) |
| LXQt | gtk settings.ini | GTK portal, nearest named accent | LXQt (lxqt.conf) | Adwaita | QTerminal: Rot-Dark/Rot-Light schemes |
| console | | | | | Linux console: palette |

Icons and fonts go through the same mechanism as the GTK theme, except on
Plasma (`kdeglobals`) and LXQt (`lxqt.conf`). Terminal profiles follow the
mode: Konsole switches profiles with Plasma's light/dark setting, the
others are rewritten by `rot theme dark|light`. MATE Terminal has no cursor
or selection colour setting and keeps its own.

## How switching works

```
/etc/rot/theme -> theme tree of the active desktop
                  /etc/rot/theme/dark/...  /etc/rot/theme/light/...
~/.local/state/rot/theme -> /etc/rot/theme/<mode>     (per user)
~/.config/rot/appearance.conf     mode=dark | mode=light
```

- At the first start of a user's session manager, `~/.local/state/rot/theme`
  is created pointing at the system default mode. An existing link is never
  replaced.
- `rot theme light|dark|toggle` writes `appearance.conf` and runs
  `/etc/rot/theme-apply <mode>` inside your session. That program belongs to
  the desktop profile: it checks that the palette has the mode, retargets
  the link and uses the desktop's own mechanism (gsettings/dconf,
  `swaymsg reload`, `plasma-apply-lookandfeel`, `xfconf-query`,
  `i3-msg reload`, ...).
- `rot theme set` (or `rot set palette|accent`) changes rot.json and builds
  a new generation; the theme files keep their names and paths, so sessions
  pick the new colours up at their next reload or login.
- Window-manager configurations include files from
  `~/.local/state/rot/theme/`, never from a store path, so a reload is
  enough.
- GTK 4/libadwaita applications follow the `color-scheme` and
  `accent-color` settings live; GTK 3 applications follow the GTK theme name
  live where a settings daemon or the portal is running; Qt 6 applications
  using the GTK 3 platform theme follow live, Qt 5 applications on their
  next start.
- The login screen and boot splash use `rot.appearance.mode` only. A user
  switch never rebuilds the initrd.

Your own settings stay yours: anything you set in your desktop's settings
application, in `~/.config/gtk-3.0`, `~/.config/gtk-4.0` or dconf takes
precedence over the system defaults. Rot never writes into
`~/.config/gtk-4.0`.

## Boot splash

The Plymouth theme draws the Rot mark small and centred on the mode's
background, with no animation and no minimum display time. Disk passphrase
prompts show the prompt, one bullet per typed character and a Caps Lock
warning; questions show the typed answer; messages and errors appear below
the field. **Esc** shows the boot messages at any time. Without usable
graphics Plymouth falls back to text on the console, and without Plymouth
the console asks for the passphrase directly. The script API offers no
keyboard-layout query, so the layout is not shown.

`boot.m1n1CustomLogo` (Apple Silicon firmware-stage logo) is not set by
default: it rebuilds m1n1 for the host. To use the Rot mark there:

```nix
boot.m1n1CustomLogo = "${config.rot.packages.rot-branding}/share/rot/branding/m1n1-logo-256.png";
```

## Icon overlay policy

`Rot-Dark` and `Rot-Light` are small Freedesktop icon themes:

```
Rot-Dark   Inherits=Papirus-Dark,hicolor
Rot-Light  Inherits=Papirus-Light,hicolor
```

- The overlay is a finite, curated list (`assets/icons/icons.nix`):
  applications shipped by Rot profiles and groups, common file types,
  places, devices, actions, status and tray icons.
- Each listed icon is the pinned Papirus artwork converted once, at build
  time, to the gray of equal luminance (BT.709 weights in linear light).
  Shapes and internal detail are unchanged; aliases stay symlinks; icon
  caches are prebuilt. Nothing is generated at runtime and nothing in the
  Nix store is modified afterwards.
- A name missing from the pinned Papirus fails the build, so the list
  cannot silently rot.
- `rot`, `rot-install`, `distributor-logo` and `start-here` use the Rot logo.
- Everything not on the list comes from Papirus unchanged and may be in
  colour. Symbolic icons are already monochrome.
- Provenance (Papirus version, GPL-3.0-only) and the conversion script are
  installed in `share/doc/rot-icons/`.
- Papirus is installed with `rot-icons`. Rot's copy (`pkgs/default.nix`)
  drops the Breeze icon theme that the Nixpkgs package propagates, which
  would otherwise keep Qt and KDE build inputs in every graphical system.
  Papirus still lists Breeze in `Inherits`; where Breeze is not
  installed the lookup falls through to `hicolor`. Plasma installs Breeze
  itself.

To add an icon, add its Papirus name under the right context in
`assets/icons/icons.nix`. Keep the list to software Rot ships and generic
names; it is not meant to cover everything.

## Adding a theme pack

A theme pack is an ordinary package plus, optionally, a catalog entry:

1. Package the theme with its upstream installation layout
   (`share/themes`, `share/icons`, `share/color-schemes`, ...). Do not patch
   applications or inject CSS.
2. For an optional extra, add it to the `appearance-extras` group
   (`modules/groups/appearance-extras.nix`); it then appears in each
   desktop's own appearance settings.
3. A new colour set is a palette, not a theme: add it to tinted-theming
   upstream, or to `assets/palette.nix` next to Rot's own (every role must
   be set). A full preset selectable with `rot.appearance.theme` needs an
   entry in `themes` in `catalog.nix` (with `modes` and `desktops`), names
   in `themes/lib.nix` (`names`), and the per-desktop files in each
   supported profile's theme tree.

## What cannot be recoloured

Rot themes what the toolkits and desktops expose. Some things keep their own
colours:

- libadwaita applications: their colours are part of the library; they
  follow light/dark and the accent colour (the nearest of GNOME's nine
  accents), not the GTK theme.
- GNOME Console: it has no colour settings; it follows libadwaita's
  dark/light style and accent. Every other profile's terminal follows the
  palette (toolkit matrix above).
- GNOME Shell, Plasma's panels and the panels of Xfce, MATE, Cinnamon and
  LXQt: they follow the GTK theme or colour scheme where they read one, and
  otherwise keep their own artwork (Cinnamon's shell stays Mint-Y).
- Applications with their own themes or embedded web UIs (Firefox and
  Thunderbird content, Electron and Chromium applications, LibreOffice
  documents, Steam, games, Flatpak applications using their own runtime
  theme).
- Icons outside the curated overlay, icons applications draw themselves,
  and images inside documents and web pages.
- Apple's firmware screens and the PC firmware/boot menu before Linux
  starts (systemd-boot uses the firmware console).
- Terminal applications that set their own 24-bit colours; the console
  palette only maps the 16 standard colours.
