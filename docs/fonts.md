# Fonts

Rot installs a small, deliberate set of fonts and makes every desktop,
toolkit and template use the same choice: the interface font, a monospace
font, a serif font and an emoji font, at one size. The choice is the same
with the `rot` and the `native` theme.

```nix
# /etc/nixos/rot.nix (or rot.json: appearance.fonts.*)
rot.appearance.fonts = {
  ui = "inter";               # menus, bars, dialogs; the sans-serif default
  monospace = "jetbrains-mono";
  serif = "dejavu-serif";
  emoji = "noto-color-emoji";
  size = 10;                  # points, 6 to 24
  coverage = "auto";          # fallback fonts for other scripts: auto, basic, full
};
```

From the command line (each builds and stages the next boot like
`rot set`; `--now` switches at once, `--dry-run` only shows the change):

```
rot theme fonts [ui|monospace|serif|emoji]   the catalog, * marks this system's
rot theme font ui ibm-plex-sans              choose a font by role
rot theme font size 11
rot set mono-font fira-code                  the same through rot set
rot set font-coverage full
rot unset font                               back to the desktop's default
```

`rot theme show` and `rot get` show the fonts the running system was built
with; `rot doctor` checks that each configured family is installed.

## Defaults

| Desktop | Interface | Monospace | Serif | Size |
|---|---|---|---|---|
| GNOME | Adwaita Sans | Adwaita Mono | DejaVu Serif | 11 |
| Plasma | Noto Sans | Hack | Noto Serif | 10 |
| every other profile | Inter | JetBrains Mono | DejaVu Serif | 10 |

GNOME and Plasma keep the fonts their designers chose; elsewhere Rot uses
Inter (made for screens: a tall x-height, open shapes, clear at 9 points on
a 1x panel and sharp at 2x) with JetBrains Mono (the same proportions,
unambiguous `0O 1lI`). DejaVu Serif is the serif default because DejaVu is
installed anyway as the fallback for symbols and scripts beyond Latin. The
emoji default is Noto Color Emoji (colour bitmaps that GTK, Qt, Firefox and
terminals all render).

The defaults cost about 47 MB: Inter 15, JetBrains Mono 11, Noto Color
Emoji 11, DejaVu 10. Upstream's own graphical default
(`fonts.enableDefaultPackages`, about 170 MB with CJK serif and Unifont) is
off; setting it to `true` in a .nix file brings it back.

## The catalog

`themes/fonts.nix` lists every font Rot offers, by role: 17 interface, 18
monospace and 13 serif families and 3 emoji fonts, each an established,
openly licensed family packaged in Nixpkgs. `rot theme fonts` shows them
with a one-line description; `/etc/rot/palettes.json` (`fonts`) carries the
same list for the installer and the rot.json schema. Only the chosen fonts
are installed. A few are large and say so in their description (Cascadia
Code about 170 MB, Fira Sans about 100 MB, Roboto Serif about 80 MB).

Any other installed family works through plain NixOS options, which Rot's
choice leads but never replaces:

```nix
fonts.packages = [ pkgs.iosevka ];
fonts.fontconfig.defaultFonts.monospace = [ "Iosevka" ];  # after Rot's choice
fonts.fontconfig.defaultFonts.monospace = lib.mkForce [ "Iosevka" ];  # instead
```

Desktop settings (GNOME's, Plasma's, Xfce's ...) still name the catalog
font; set the same family there, or in rot.json, to change it everywhere.

To add a catalog entry: give it an id, its display `name`, the fontconfig
`family` exactly as `fc-list : family` prints it, the Nixpkgs `package`
attribute, its `category` and a `note`. Check the family name against the
package before committing:

```sh
out=$(nix build --no-link --print-out-paths nixpkgs#<package>)
find -L "$out" -name '*.[ot]t[fc]' -print0 | xargs -0 fc-scan --format '%{family}\n' | sort -u
```

## Where the choice goes

Every consumer reads the resolved fonts from `themes/palettes` (the `font`,
`monoFont`, `serifFont`, `emojiFont` and `fontSize` roles), so one setting
reaches:

- fontconfig: the four families lead `fonts.fontconfig.defaultFonts`
  (`sans-serif`, `monospace`, `serif`, `emoji`), followed by the fallbacks
  below. Applications that ask for "Sans" or "Monospace" get the choice;
- GTK and Qt: `org.gnome.desktop.interface` font-name, document-font-name
  and monospace-font-name, `/etc/xdg/gtk-{3,4}.0/settings.ini`, XSETTINGS
  (`Gtk/FontName`) in the X11 window-manager profiles, and Qt through its
  GTK platform theme;
- each full desktop's own settings: Plasma's `kdeglobals` (general, fixed,
  menu, toolbar, window title and smallest readable fonts), Xfce's xfconf
  (`/Gtk/FontName`, `/Gtk/MonospaceFontName`, the xfwm4 title font), MATE's
  `org.mate.interface`, Cinnamon's `org.cinnamon.desktop.interface`, LXQt's
  `lxqt.conf` and QTerminal;
- every Rot template: sway, i3, Hyprland and niri bars and titles, waybar,
  polybar, tint2, awesome, Openbox, fuzzel, rofi, mako, dunst, swaylock,
  foot and Alacritty.

Desktop fonts are system defaults: a font you choose in your desktop's own
settings is yours and survives `rot theme dark|light`.

## Size and spacing

`size` is the interface and monospace size in points. The desktop's native
size is the default (GNOME 11, elsewhere 10). Window-manager bars and menus
are sized from it (`themes/lib.nix` `sizes`: a bar is 1.8 times the font's
pixel height, a menu row 1.6 times), so a larger font grows the bar instead
of clipping it:

| Profile | Follows the size through |
|---|---|
| sway, Hyprland, niri | waybar and title bars size themselves from the font |
| i3 | i3bar and title bars size themselves from the font |
| awesome | wibar and menu height in `dpi()` units (`@barHeight@`, `@menuHeight@`) |
| bspwm | polybar height in points at the panel's DPI (`@barHeightPt@`) |
| Openbox | tint2 panel height in device pixels (`@barHeightPx@`) |
| full desktops | their own panels and spacing, unchanged |

## Display scale and rendering

Points are physical: a 10-point font is 13 pixels at 1x and 27 at 2x.
Scaling comes from the display:

- Wayland profiles scale the built-in panel by `rot.hardware.internalDisplay`
  (2 on the MacBooks); everything, bars included, scales with it.
- X11 window-manager profiles have no per-output scale: the panel's scale
  becomes the server DPI (`Xft.dpi`), GTK's window scale and the bar sizes
  above, which Rot multiplies by the scale.
- Full desktops keep their own per-user display settings.

Font rendering follows the built-in panel (`themes/lib.nix`
`fontRendering`), in fontconfig and in every desktop's own keys (XSETTINGS
`Xft/*`, `org.gnome.desktop.interface`, `org.mate.font-rendering`,
`org.cinnamon.settings-daemon.plugins.xsettings`, Xfce's xsettings):

| Display | Antialiasing | Hinting |
|---|---|---|
| no built-in panel, or scale below 2 | grayscale | slight: stems snap to the pixel grid vertically, shapes stay true |
| HiDPI built-in panel (scale 2 and up) | grayscale | none: at 2x hinting only distorts letterforms |

Grayscale antialiasing avoids colour fringes on OLED, rotated and unknown
subpixel layouts. A known RGB LCD at 1x can use subpixel rendering:

```nix
fonts.fontconfig.subpixel.rgba = "rgb";
```

## Fallbacks and coverage

After the chosen family each fontconfig list falls back to DejaVu (Latin,
Greek, Cyrillic, Arabic, Hebrew, Armenian, Georgian, symbols). `coverage`
decides what follows:

| coverage | Adds | Size |
|---|---|---|
| `basic` | nothing | |
| `auto` (default) | Noto for the scripts of `i18n.defaultLocale`, `i18n.extraLocaleSettings` and `i18n.extraLocales` (Arabic, Hebrew, Indic, Thai, Ethiopic ...), and Noto Sans CJK for Chinese, Japanese and Korean locales, in the region of the locale | Noto 51 MB, CJK 65 MB |
| `full` | all of Noto and Noto Sans CJK | 116 MB |

The catalog's Noto entries name Noto's Latin, Greek and Cyrillic subset
(10 MB); with Noto coverage the full package takes its place, under the same
family names. Plasma's own Noto follows the same rule.
