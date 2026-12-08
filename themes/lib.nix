# Rot theme library: palette access, theme/icon/colour-scheme names, build-time
# template rendering and the shared gsettings apply program.
#
#   themeLib = import ../../themes/lib.nix { inherit lib pkgs; };
#
#   themeLib.palette                  assets/palette.nix (plain data)
#   themeLib.names "rot-minimal" "dark"
#     => { gtkTheme = "Rot-Minimal-Dark"; iconTheme = "Rot-Dark";
#          cursorTheme = "Adwaita"; cursorSize = 24;
#          kdeColors = "RotMinimalDark"; qtColors = "Rot-Minimal-Dark";
#          colorScheme = "prefer-dark"; }
#   themeLib.tokens "rot-minimal" "dark"   every @token@ value as a string
#   themeLib.mkThemeTree { name; templates ? { }; native ? { }; }
#     => derivation with <theme>/<mode>/<file> for theme in rot-minimal,
#        rot-contrast, native and mode in dark, light
#   themeLib.gsettingsApply           package: rot-gsettings-apply <theme> <mode>
#
# Template rendering happens at build time with stdenv's `substitute`. A
# template does not need to use every token; any `@lowerCamel@` placeholder
# left after substitution (a misspelt or unknown token) fails the build with
# the file name and the offending placeholders.
{ lib, pkgs }:
let
  inherit (lib)
    concatMapStrings
    concatStringsSep
    escapeShellArg
    mapAttrsToList
    optionalString
    ;

  palette = import ../assets/palette.nix;
  colors = import ./colors.nix { inherit lib; };

  themes = [
    "rot-minimal"
    "rot-contrast"
    "native"
  ];
  rotThemes = [
    "rot-minimal"
    "rot-contrast"
  ];
  modes = [
    "dark"
    "light"
  ];

  showList = l: concatStringsSep ", " l;

  checkThemeMode =
    fn: theme: mode:
    if !(builtins.elem theme themes) then
      throw "themes/lib.nix ${fn}: unknown theme ${builtins.toJSON theme} (expected one of ${showList themes})"
    else if !(builtins.elem mode modes) then
      throw "themes/lib.nix ${fn}: unknown mode ${builtins.toJSON mode} (expected one of ${showList modes})"
    else
      true;

  capitalize = s: lib.toUpper (builtins.substring 0 1 s) + builtins.substring 1 (-1) s;

  # Theme, icon and colour-scheme names for a theme/mode pair.
  #
  # `native` means the plain upstream GTK/KDE defaults: GTK3's built-in
  # Adwaita (its dark variant for dark mode), the Adwaita icon and cursor
  # themes and KDE's Breeze colour schemes. Desktop adapters that have their
  # own native look (Xfce, MATE, Cinnamon, LXQt, Plasma) use their own
  # upstream names instead. `qtColors` is empty for native: no Rot palette.
  names =
    theme: mode:
    assert checkThemeMode "names" theme mode;
    let
      dark = mode == "dark";
      Mode = if dark then "Dark" else "Light";
      common = {
        cursorTheme = "Adwaita";
        cursorSize = 24;
        colorScheme = if dark then "prefer-dark" else "prefer-light";
      };
      base = if theme == "rot-minimal" then "Minimal" else "Contrast";
    in
    common
    // (
      if theme == "native" then
        {
          gtkTheme = if dark then "Adwaita-dark" else "Adwaita";
          iconTheme = "Adwaita";
          kdeColors = "Breeze${Mode}";
          qtColors = "";
        }
      else
        {
          gtkTheme = "Rot-${base}" + optionalString dark "-Dark";
          iconTheme = "Rot-${Mode}";
          kdeColors = "Rot${base}${Mode}";
          qtColors = "Rot-${base}-${Mode}";
        }
    );

  # Every @token@ of a Rot theme/mode as strings.
  tokens =
    theme: mode:
    assert checkThemeMode "tokens" theme mode;
    let
      p =
        palette.${theme}.${mode}
          or (throw "themes/lib.nix tokens: theme ${theme} has no palette (native themes are not rendered)");
      toStr =
        k: v:
        if builtins.isString v then
          v
        else if builtins.isInt v then
          toString v
        else
          throw "assets/palette.nix: ${theme}.${mode}.${k} must be a string or an integer";
      paletteTokens = lib.mapAttrs toStr p;
      hexTokens = lib.mapAttrs' (k: v: lib.nameValuePair "hex${capitalize k}" (colors.bare v)) (
        lib.filterAttrs (_: colors.isColor) p
      );
      nameTokens = lib.mapAttrs (k: toStr k) (names theme mode);
      metaTokens = { inherit mode theme; };
      all = [
        paletteTokens
        hexTokens
        nameTokens
        metaTokens
      ];
      duplicates = lib.filter (k: lib.length (lib.filter (s: s ? ${k}) all) > 1) (
        lib.unique (lib.concatMap builtins.attrNames all)
      );
    in
    if duplicates != [ ] then
      throw "themes/lib.nix tokens: token names defined twice: ${showList duplicates}"
    else
      lib.foldl' (a: b: a // b) { } all;

  validTreeName = n: builtins.match "[A-Za-z0-9][A-Za-z0-9._+-]*" n != null;

  # Relative file path inside a theme/mode directory: no empty, "." or ".."
  # components, no leading slash.
  validFile =
    f:
    let
      parts = lib.splitString "/" f;
    in
    f != ""
    && lib.all (c: c != "" && c != "." && c != ".." && builtins.match "[A-Za-z0-9._@+-]+" c != null) parts;

  checkFiles =
    what: attrs:
    let
      bad = lib.filter (f: !validFile f) (builtins.attrNames attrs);
    in
    if bad == [ ] then
      true
    else
      throw "themes/lib.nix mkThemeTree: invalid ${what} file names (must be relative paths of [A-Za-z0-9._@+-] components): ${showList bad}";

  mkThemeTree =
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
        theme: mode:
        concatStringsSep " " (
          mapAttrsToList (
            k: v: "--replace-quiet ${escapeShellArg "@${k}@"} ${escapeShellArg v}"
          ) (tokens theme mode)
        );

      renderOne = theme: mode: file: src: ''
        render ${escapeShellArg "${src}"} ${escapeShellArg "${theme}/${mode}/${file}"} ${substitutionArgs theme mode}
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
        copy ${escapeShellArg "${nativeSource mode file v}"} ${escapeShellArg "native/${mode}/${file}"}
      '';
    in
    pkgs.runCommandLocal "rot-theme-${name}"
      {
        passthru = {
          inherit themes modes;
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

        ${concatMapStrings (
          theme: concatMapStrings (mode: "mkdir -p \"$out/${theme}/${mode}\"\n") modes
        ) themes}
        ${concatMapStrings (
          theme:
          concatMapStrings (
            mode: concatStringsSep "" (mapAttrsToList (renderOne theme mode) templates)
          ) modes
        ) rotThemes}
        ${concatMapStrings (mode: concatStringsSep "" (mapAttrsToList (copyOne mode) native)) modes}
      '';

  # rot-gsettings-apply <theme> <mode>
  #
  # Sets org.gnome.desktop.interface gtk-theme, icon-theme, cursor-theme,
  # cursor-size and color-scheme (and accent-color 'slate' for Rot themes,
  # reset for native) in the running user session through gsettings/dconf.
  # Portals and GTK/libadwaita/Qt-gtk3 applications follow these keys live.
  gsettingsApply =
    let
      schemaDir = pkgs.glib.getSchemaPath pkgs.gsettings-desktop-schemas;
      caseFor =
        theme: mode:
        let
          n = names theme mode;
        in
        ''
          ${theme}/${mode})
            gtk_theme=${escapeShellArg n.gtkTheme}
            icon_theme=${escapeShellArg n.iconTheme}
            cursor_theme=${escapeShellArg n.cursorTheme}
            cursor_size=${toString n.cursorSize}
            color_scheme=${escapeShellArg n.colorScheme}
            accent=${if theme == "native" then "''" else "slate"}
            ;;
        '';
    in
    pkgs.writeShellApplication {
      name = "rot-gsettings-apply";
      runtimeInputs = [ pkgs.glib ];
      text = ''
        usage() {
          echo "usage: rot-gsettings-apply ${concatStringsSep "|" themes} ${concatStringsSep "|" modes}" >&2
          exit 2
        }

        if [ "$#" -ne 2 ]; then
          usage
        fi

        case "$1/$2" in
        ${concatMapStrings (theme: concatMapStrings (caseFor theme) modes) themes}
          *)
            echo "rot-gsettings-apply: unknown theme or mode: $1 $2" >&2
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
    palette
    colors
    themes
    rotThemes
    modes
    names
    tokens
    mkThemeTree
    gsettingsApply
    ;
}
