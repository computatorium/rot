# Rot theme library: the resolved appearance ("look"), theme/icon/colour-
# scheme names, build-time template rendering and the gsettings apply program.
#
#   themeLib = import ../../themes/lib.nix { inherit lib pkgs; };
#   look = themeLib.look config.rot.appearance;
#
#   look.modes                    the modes this appearance has: both for
#                                 two-variant palettes and `native`, else the
#                                 palette's one variant
#   themeLib.roles look "dark"    role colours, accent and fonts (see
#                                 themes/palettes/default.nix)
#   themeLib.names look "dark"
#     => { gtkTheme = "Rot-Dark"; iconTheme = "Rot-Dark";
#          cursorTheme = "Adwaita"; cursorSize = 24; kdeColors = "RotDark";
#          qtColors = "Rot-Dark"; colorScheme = "prefer-dark"; }
#   themeLib.sizes look           bar, menu and tray sizes that follow the font
#   themeLib.fontRendering rot.hardware.internalDisplay
#     => { hidpi; hinting; antialias; xftHintStyle; xsettings; }
#   themeLib.tokens look "dark"   every @token@ value as a string
#   themeLib.mkThemeTree look { name; templates ? { }; native ? { }; }
#     => derivation with <mode>/<file> for every mode of the look; for a
#        one-variant palette the other mode is a link to it
#   themeLib.gsettingsApply look  package: rot-gsettings-apply <mode>
#
# Template rendering happens at build time with stdenv's `substitute`. A
# template does not need to use every token; any `@lowerCamel@` placeholder
# left after substitution (a misspelt or unknown token) fails the build with
# the file name and the offending placeholders.
#
# Theme names do not depend on the palette: a palette change rebuilds the
# themes under the same names, so names stored in user settings stay valid.
{ lib, pkgs }:
let
  inherit (lib)
    concatMapStrings
    concatStringsSep
    escapeShellArg
    mapAttrsToList
    ;

  pal = import ./palettes { inherit lib; };
  inherit (pal) colors;

  modes = pal.modeNames;

  look =
    a:
    pal.resolve (
      {
        inherit (a)
          theme
          palette
          accent
          mode
          ;
      }
      // lib.optionalAttrs (a ? fonts) { inherit (a) fonts; }
      // lib.optionalAttrs (a ? pixelScale) { inherit (a) pixelScale; }
    );

  checkMode =
    fn: l: mode:
    if builtins.elem mode l.modes then
      true
    else
      throw "themes/lib.nix ${fn}: the ${l.palette} palette has no ${builtins.toJSON mode} mode (available: ${concatStringsSep ", " l.modes})";

  capitalize = s: lib.toUpper (builtins.substring 0 1 s) + builtins.substring 1 (-1) s;

  roles =
    l: mode:
    if l.native then
      throw "themes/lib.nix roles: the native theme has no Rot palette"
    else
      assert checkMode "roles" l mode;
      l.roles mode;

  # `native` means the plain upstream GTK/KDE defaults: GTK3's built-in
  # Adwaita (its dark variant for dark mode), the Adwaita icon and cursor
  # themes and KDE's Breeze colour schemes. Desktop adapters that have their
  # own native look (Xfce, MATE, Cinnamon, LXQt, Plasma) use their own
  # upstream names instead. `qtColors` is empty for native: no Rot palette.
  names =
    l: mode:
    assert checkMode "names" l mode;
    let
      dark = mode == "dark";
      Mode = capitalize mode;
    in
    {
      cursorTheme = "Adwaita";
      cursorSize = 24;
      colorScheme = if dark then "prefer-dark" else "prefer-light";
    }
    // (
      if l.native then
        {
          gtkTheme = if dark then "Adwaita-dark" else "Adwaita";
          iconTheme = "Adwaita";
          kdeColors = "Breeze${Mode}";
          qtColors = "";
        }
      else
        {
          gtkTheme = if dark then "Rot-Dark" else "Rot";
          iconTheme = "Rot-${Mode}";
          kdeColors = "Rot${Mode}";
          qtColors = "Rot-${Mode}";
        }
    );

  # Sizes that follow the interface font, so bars, menus and tray icons
  # grow with it instead of clipping: logical pixels at 96 DPI (`barHeight`,
  # `menuHeight`, `trayIconSize`; scaled by Wayland compositors and by
  # awesome's dpi()), device pixels for X11 programs that take plain pixels
  # (`barHeightPx`, `trayIconSizePx`), and points (`barHeightPt`).
  sizes =
    l:
    let
      round = x: builtins.floor (x + 0.5);
      px = l.fonts.fontSize * 4.0 / 3;
      bar = round (px * 1.8);
      tray = bar - 6;
      scaled = n: round (n * l.pixelScale);
    in
    {
      barHeight = bar;
      barHeightPt = round (l.fonts.fontSize * 1.8);
      barHeightPx = scaled bar;
      menuHeight = round (px * 1.6);
      trayIconSize = tray;
      trayIconSizePx = scaled tray;
    };

  # Font rendering for rot.hardware.internalDisplay: grayscale antialiasing
  # everywhere (no colour fringes on OLED, rotated or unknown subpixel
  # layouts); slight hinting for crisp stems at 1x, none on HiDPI panels
  # (scale 2 and up), where hinting only distorts the letterforms. Every
  # desktop writes these into its own settings: fontconfig, the XSETTINGS
  # Xft keys and the GNOME, MATE and Cinnamon rendering keys.
  fontRendering =
    display:
    let
      hidpi = display != null && display.scale >= 2;
      hinting = if hidpi then "none" else "slight";
    in
    {
      inherit hidpi hinting;
      antialias = "grayscale";
      xftHintStyle = "hint${hinting}";
      xsettings = ''
        Xft/Antialias 1
        Xft/Hinting ${if hidpi then "0" else "1"}
        Xft/HintStyle "hint${hinting}"
        Xft/RGBA "none"
      '';
    };

  # Every @token@ of a Rot look and mode as strings: the roles (with the
  # fonts), `hex<Role>` without "#", the palette's base16/base24 colours
  # (`base00` ...), the terminal colours `ansi0` ... `ansi15`, the names
  # above, the sizes above, and `mode`, `theme`, `palette`, `accentName`.
  tokens =
    l: mode:
    let
      r = roles l mode;
      toStr =
        k: v:
        if builtins.isString v then
          v
        else if builtins.isInt v then
          toString v
        else
          throw "themes/lib.nix tokens: role ${k} must be a string or an integer";
      ansi = lib.listToAttrs (lib.imap0 (i: c: lib.nameValuePair "ansi${toString i}" c) (l.ansi mode));
      colorTokens = lib.mapAttrs toStr r // (l.entry mode).colors // ansi;
      hexTokens = lib.mapAttrs' (k: v: lib.nameValuePair "hex${capitalize k}" (colors.bare v)) (
        lib.filterAttrs (_: colors.isColor) colorTokens
      );
      nameTokens = lib.mapAttrs toStr (names l mode // sizes l);
      metaTokens = {
        inherit mode;
        inherit (l) theme palette;
        accentName = l.accent;
      };
      all = [
        colorTokens
        hexTokens
        nameTokens
        metaTokens
      ];
      duplicates = lib.filter (k: lib.length (lib.filter (s: s ? ${k}) all) > 1) (
        lib.unique (lib.concatMap builtins.attrNames all)
      );
    in
    if duplicates != [ ] then
      throw "themes/lib.nix tokens: token names defined twice: ${concatStringsSep ", " duplicates}"
    else
      lib.foldl' (a: b: a // b) { } all;

  validTreeName = n: builtins.match "[A-Za-z0-9][A-Za-z0-9._+-]*" n != null;

  # Relative file path inside a mode directory: no empty, "." or ".."
  # components, no leading slash.
  validFile =
    f:
    let
      parts = lib.splitString "/" f;
    in
    f != ""
    && lib.all (
      c: c != "" && c != "." && c != ".." && builtins.match "[A-Za-z0-9._@+-]+" c != null
    ) parts;

  checkFiles =
    what: attrs:
    let
      bad = lib.filter (f: !validFile f) (builtins.attrNames attrs);
    in
    if bad == [ ] then
      true
    else
      throw "themes/lib.nix mkThemeTree: invalid ${what} file names (must be relative paths of [A-Za-z0-9._@+-] components): ${concatStringsSep ", " bad}";

  mkThemeTree =
    l:
    {
      name,
      templates ? { },
      native ? { },
    }:
    assert
      validTreeName name || throw "themes/lib.nix mkThemeTree: invalid name ${builtins.toJSON name}";
    assert checkFiles "template" templates;
    assert checkFiles "native" native;
    let
      substitutionArgs =
        mode:
        concatStringsSep " " (
          mapAttrsToList (k: v: "--replace-quiet ${escapeShellArg "@${k}@"} ${escapeShellArg v}") (
            tokens l mode
          )
        );

      renderOne = mode: file: src: ''
        render ${escapeShellArg "${src}"} ${escapeShellArg "${mode}/${file}"} ${substitutionArgs mode}
      '';

      # A native entry is a file or directory used for both modes, or an
      # attribute set { dark = ...; light = ...; } with one source per mode.
      nativeSource =
        mode: file: v:
        if builtins.isAttrs v && !(lib.isDerivation v) then
          v.${mode} or (throw "themes/lib.nix mkThemeTree ${name}: native.\"${file}\" has no `${mode}` entry")
        else
          v;

      copyOne = mode: file: v: ''
        copy ${escapeShellArg "${nativeSource mode file v}"} ${escapeShellArg "${mode}/${file}"}
      '';

      # A one-variant palette keeps both directories: the missing mode is a
      # link to the present one, so a user's link that still names the other
      # mode after a palette change shows the palette instead of nothing.
      missingModes = lib.subtractLists l.modes modes;

      modeScript =
        mode:
        "mkdir -p \"$out/${mode}\"\n"
        + concatStringsSep "" (
          if l.native then mapAttrsToList (copyOne mode) native else mapAttrsToList (renderOne mode) templates
        );
    in
    pkgs.runCommandLocal "rot-theme-${name}"
      {
        passthru = {
          inherit (l) modes;
          templateFiles = builtins.attrNames templates;
          nativeFiles = builtins.attrNames native;
        };
      }
      ''
        render() {
          local src="$1" dest="$out/$2"
          shift 2
          if [ ! -f "$src" ]; then
            echo "rot-theme-${name}: template $src is not a regular file" >&2
            exit 1
          fi
          mkdir -p "$(dirname "$dest")"
          substitute "$src" "$dest" "$@"
          if [ -x "$src" ]; then chmod +x "$dest"; fi
          local leftover
          leftover=$(grep -Eno '@[a-z][A-Za-z0-9]*@' "$dest" || true)
          if [ -n "$leftover" ]; then
            echo "rot-theme-${name}: unknown placeholders in $src (rendered as ''${dest#"$out/"}):" >&2
            echo "$leftover" >&2
            exit 1
          fi
        }

        copy() {
          local src="$1" dest="$out/$2"
          mkdir -p "$(dirname "$dest")"
          if [ -d "$src" ]; then
            mkdir -p "$dest"
            cp -r --no-preserve=mode,ownership "$src"/. "$dest"/
          elif [ -f "$src" ]; then
            install -m 0644 "$src" "$dest"
            if [ -x "$src" ]; then chmod +x "$dest"; fi
          else
            echo "rot-theme-${name}: native source $src does not exist" >&2
            exit 1
          fi
        }

        ${concatMapStrings modeScript l.modes}
        ${concatMapStrings (m: "ln -s ${builtins.head l.modes} \"$out/${m}\"\n") missingModes}
      '';

  # rot-gsettings-apply <mode>
  #
  # Sets org.gnome.desktop.interface gtk-theme, icon-theme, cursor-theme,
  # cursor-size, color-scheme and accent-color (reset for native) in the
  # running user session through gsettings/dconf. Portals and
  # GTK/libadwaita/Qt-gtk3 applications follow these keys live.
  gsettingsApply =
    l:
    let
      schemaDir = pkgs.glib.getSchemaPath pkgs.gsettings-desktop-schemas;
      caseFor =
        mode:
        let
          n = names l mode;
        in
        ''
          ${mode})
            gtk_theme=${escapeShellArg n.gtkTheme}
            icon_theme=${escapeShellArg n.iconTheme}
            cursor_theme=${escapeShellArg n.cursorTheme}
            cursor_size=${toString n.cursorSize}
            color_scheme=${escapeShellArg n.colorScheme}
            accent=${if l.native then "''" else l.gnomeAccent mode}
            ;;
        '';
    in
    pkgs.writeShellApplication {
      name = "rot-gsettings-apply";
      runtimeInputs = [ pkgs.glib ];
      text = ''
        usage() {
          echo "usage: rot-gsettings-apply ${concatStringsSep "|" l.modes}" >&2
          exit 2
        }

        if [ "$#" -ne 1 ]; then
          usage
        fi

        case "$1" in
        ${concatMapStrings caseFor l.modes}
          *)
            echo "rot-gsettings-apply: the ${l.palette} palette has no $1 mode" >&2
            usage
            ;;
        esac

        if [ -z "''${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
          if [ -n "''${XDG_RUNTIME_DIR:-}" ] && [ -S "$XDG_RUNTIME_DIR/bus" ]; then
            export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
          else
            echo "rot-gsettings-apply: no D-Bus session bus; run this inside a graphical user session" >&2
            exit 1
          fi
        fi

        if ! gdbus call --session --timeout 5 \
          --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
          --method org.freedesktop.DBus.GetId >/dev/null 2>&1; then
          echo "rot-gsettings-apply: the session bus at $DBUS_SESSION_BUS_ADDRESS is not reachable" >&2
          exit 1
        fi

        # Write through dconf explicitly; without the dconf GIO module gsettings
        # silently falls back to an in-memory backend.
        export GSETTINGS_BACKEND=dconf
        export GIO_EXTRA_MODULES=${pkgs.dconf.lib}/lib/gio/modules
        export GSETTINGS_SCHEMA_DIR=${schemaDir}
        schema=org.gnome.desktop.interface

        gsettings set "$schema" gtk-theme "$gtk_theme"
        gsettings set "$schema" icon-theme "$icon_theme"
        gsettings set "$schema" cursor-theme "$cursor_theme"
        gsettings set "$schema" cursor-size "$cursor_size"
        gsettings set "$schema" color-scheme "$color_scheme"

        keys=$(gsettings list-keys "$schema")
        if grep -qx accent-color <<<"$keys"; then
          if [ -n "$accent" ]; then
            gsettings set "$schema" accent-color "$accent"
          else
            gsettings reset "$schema" accent-color
          fi
        fi
      '';
    };
in
{
  inherit
    pal
    colors
    modes
    look
    roles
    names
    sizes
    fontRendering
    tokens
    mkThemeTree
    gsettingsApply
    ;
}
