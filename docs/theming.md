# Theming

Rot's look comes from one data file, a handful of build-time packages and
each desktop's own settings mechanism. Nothing is generated at login, no
service runs for it, and switching between light and dark needs neither root
nor a rebuild.

```nix
# /etc/nixos/rot.nix
rot.appearance.theme = "rot-minimal";   # or "rot-contrast", "native"
rot.appearance.mode  = "dark";          # default for new sessions, login screen, boot splash
rot.boot.splash      = true;            # Plymouth splash (text boot when false)
```

## Palette

`assets/palette.nix` is plain data. Every theme and mode has the same keys.

| Token | Minimal dark | Minimal light | Contrast dark | Contrast light | Used for |
|---|---|---|---|---|---|
| `background` | `#000000` | `#ffffff` | `#000000` | `#ffffff` | windows, bars, splash |
| `text` | `#ffffff` | `#000000` | `#ffffff` | `#000000` | text |
| `focused` | `#ffffff` | `#000000` | `#ffffff` | `#000000` | focused border |
| `unfocused` | `#777777` | `#888888` | `#aaaaaa` | `#555555` | unfocused border, field outlines |
| `separator` | `#333333` | `#cccccc` | `#666666` | `#888888` | lines between areas |
| `surface` | `#111111` | `#f2f2f2` | `#141414` | `#f0f0f0` | header bars, menus, popovers, fields |
| `muted` | `#aaaaaa` | `#555555` | `#cccccc` | `#333333` | secondary text, inactive titles |
| `selection` | `#444444` | `#c4c4c4` | `#555555` | `#b0b0b0` | selected rows |
| `selectionText` | `#ffffff` | `#000000` | `#ffffff` | `#000000` | text on `selection` |
| `urgent` | `#ffffff` | `#000000` | `#ffffff` | `#000000` | urgent/destructive (inverted) |
| `urgentText` | `#000000` | `#ffffff` | `#000000` | `#ffffff` | text on `urgent` |

`font` is Inter, `monoFont` JetBrains Mono, `fontSize` 10 (points).

Contrast against `background` (WCAG 2): `text`, `muted` and `selectionText`
(on `selection`) are at least 4.5:1. `unfocused` is a non-text indicator and
at least 3:1 (rot-minimal light `#888888` is 3.5:1, every other `unfocused`
is at least 4.5:1); `separator` is decorative.

State is never colour alone: urgent and active states are also shown by
inversion, weight or a text label, so the grayscale palette stays readable.

## Presets

| Preset | What it is |
|---|---|
| `rot-minimal` | Black, white and gray; thin borders, plain backgrounds, Rot icons over Papirus. The default for every graphical profile. |
| `rot-contrast` | Rot Minimal with stronger separators, borders and secondary text, for low-contrast panels and projectors. |
| `native` | The desktop's original appearance and icons. Light and dark still switch, through the desktop's own setting. |

With a Rot preset, both Rot presets in both modes are installed, so
`rot theme` switches modes without a rebuild. With `native`, none of the Rot
theme packages (`rot-gtk-theme`, `rot-qt-colors`, `rot-icons` and Papirus)
are installed.

## What gets built

All of this is produced at build time from the palette:

| Package | Contents |
|---|---|
| `rot-gtk-theme` | GTK themes `Rot-Minimal`, `Rot-Minimal-Dark`, `Rot-Contrast`, `Rot-Contrast-Dark`: adw-gtk3 with only its named colours redefined (GTK 3 and GTK 4 `gtk-4.0/` stylesheets), plus xfwm4, Openbox and Metacity/Marco window decorations. |
| `rot-qt-colors` | KDE colour schemes `RotMinimalDark` ... `RotContrastLight`, qt5ct/qt6ct colour files `Rot-*-*.conf`, LXQt palettes `Rot-*-*`. |
| `rot-icons` | Icon themes `Rot-Dark` and `Rot-Light` (below). |
| `rot-branding` | Logo mark, wordmark and lockup as SVG (black, white) and PNG exports. |
| `rot-plymouth` | Plymouth themes `rot` (dark) and `rot-light`. |

Desktop profiles render their own small configuration templates (window
manager colours, bar styles, ...) with `themes/lib.nix`, which substitutes
`@token@` placeholders: every palette key, `@hexKey@` without `#`, and the
names `@gtkTheme@`, `@iconTheme@`, `@cursorTheme@`, `@kdeColors@`,
`@qtColors@`, `@colorScheme@`, `@mode@`, `@theme@`. An unknown placeholder
fails the build.

Shared defaults (`modules/appearance`) for every graphical profile:

- fonts Inter, JetBrains Mono, DejaVu and Noto Color Emoji, and fontconfig
  defaults (sans: Inter; monospace: JetBrains Mono). Noto Sans/Serif (most
  other scripts) and Noto Sans CJK come with the `appearance-extras` group;
- with a Rot preset, the Rot theme packages above (installed by the
  appearance module; desktops add only what their own settings need);
- GTK theme, icon theme, cursor (Adwaita, 24 px), colour scheme and fonts as
  system dconf defaults (`org.gnome.desktop.interface`) and in
  `/etc/xdg/gtk-3.0/settings.ini` and `/etc/xdg/gtk-4.0/settings.ini`;
- outside Plasma and LXQt, Qt applications use the GTK 3 platform theme and
  so follow the GTK theme, icons and fonts;
- the Linux console uses a gray ramp instead of the 16 colours (all
  profiles, both modes; not with `native`).

Each desktop overrides what its own settings system owns: Plasma uses the
KDE colour schemes, LXQt its palettes, Xfce xfconf, and so on.

## How switching works

```
/etc/rot/theme -> theme tree of the active desktop for rot.appearance.theme
                  /etc/rot/theme/dark/...  /etc/rot/theme/light/...
~/.local/state/rot/theme -> /etc/rot/theme/<mode>     (per user)
~/.config/rot/appearance.conf     mode=dark | mode=light
```

- At the first start of a user's session manager, `~/.local/state/rot/theme`
  is created pointing at the system default mode. An existing link is never
  replaced.
- `rot theme light|dark|toggle` writes `appearance.conf` and runs
  `/etc/rot/theme-apply <mode>` inside your session. That program belongs to
  the desktop profile: it retargets the link and uses the desktop's own
  mechanism (gsettings/dconf, `swaymsg reload`,
  `plasma-apply-colorscheme`, `xfconf-query`, `i3-msg reload`, ...).
- Window-manager configurations include files from
  `~/.local/state/rot/theme/`, never from a store path, so a reload is
  enough.
- GTK 4/libadwaita applications follow the `color-scheme` setting live; GTK 3
  applications follow the GTK theme name live where a settings daemon or
  the portal is running; Qt 6 applications using the GTK 3 platform theme
  follow live, Qt 5 applications on their next start.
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
3. For a full preset selectable with `rot.appearance.theme`, add an entry to
   `themes` in `catalog.nix` (with `modes` and `desktops`), a palette entry
   in `assets/palette.nix` if it is palette-driven, names in
   `themes/lib.nix` (`names`), and the per-desktop files in each
   supported profile's theme tree. Profiles that do not support it leave it
   out of their `themes` list; the option's assertion then rejects it there.

## What cannot be recoloured

Rot themes what the toolkits and desktops expose. Some things keep their own
colours:

- libadwaita applications: their colours are part of the library; they
  follow light/dark and the accent colour (Rot sets `slate`, the gray
  accent), not the GTK theme.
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
