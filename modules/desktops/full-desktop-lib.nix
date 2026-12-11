# Appearance adapter shared by the full desktop profiles (plasma, gnome,
# xfce, lxqt, mate, cinnamon). This file is not a NixOS module; a profile
# imports it inside its own `let`:
#
#   full = import ./full-desktop-lib.nix { inherit config lib pkgs; };
#
# A profile describes, per mode, the settings its own settings system owns:
#
#   full.gsetting { schema = "org.mate.interface"; path = "/org/mate/desktop/interface/";
#                   key = "gtk-theme"; value = "Menta"; }
#   full.xfconf   { channel = "xsettings"; property = "/Net/ThemeName"; value = "Adwaita"; }
#
# A relocatable schema (terminal profiles) adds `relocatable = true`; its
# settings live at `path` and are addressed as SCHEMA:PATH.
#
# A gsettings `value` is a Nix value that `lib.gvariant.mkValue` accepts
# (string, bool, list, or an explicit `lib.gvariant` value). `value = null`
# means "the upstream default": the schema default including the vendor and
# NixOS overrides of the running session. xfconf values are strings typed by
# `type` (string, bool, int); they are always explicit.
#
#   full.mkTree { name; settings = mode: [ entries ]; files ? mode: { };
#                 schemaPackages ? [ ]; }
#     => store tree with dark/ and light/ (installed as /etc/rot/theme), each
#        holding gsettings.tsv, xfconf.tsv and the extra files. Every
#        gsettings entry is checked at build time against the schemas of
#        `schemaPackages`: the schema and key must exist and the value must
#        be accepted by the schema.
#   full.dconfDatabase entries
#     => a `programs.dconf.profiles.<p>.databases` element for the system mode
#        (entries with `value = null` are left out).
#   full.xfconfChannels entries
#     => { <channel> = <xml text>; } system defaults for
#        /etc/xdg/xfce4/xfconf/xfce-perchannel-xml.
#   full.mkApply { ... }
#     => the `rot.session.themeApply` package (/etc/rot/theme-apply <mode>).
{
  config,
  lib,
  pkgs,
}:
let
  inherit (lib)
    concatMapStrings
    concatMapStringsSep
    concatStringsSep
    escapeShellArg
    escapeShellArgs
    filter
    ;

  cfg = config.rot;
  themeLib = import ../../themes/lib.nix { inherit lib pkgs; };
  session = import ./common/session-lib.nix { inherit config lib pkgs; };

  theme = cfg.appearance.theme;
  systemMode = cfg.appearance.mode;
  isNative = theme == "native";
  look = themeLib.look cfg.appearance;
  # The modes this appearance has; a one-variant palette has one, and the
  # tree links the other mode's directory to it.
  inherit (look) modes;

  names = mode: themeLib.names look mode;

  # Role colours and fonts of a mode (themes/palettes/default.nix).
  palette = mode: themeLib.roles look mode;
  tokens = mode: themeLib.tokens look mode;

  # Greeters that draw light text in both modes: the dark background, or a
  # light-only palette's (dark) text colour.
  greeterBackground =
    if builtins.elem "dark" modes then (palette "dark").background else (palette "light").text;

  fail = msg: throw "modules/desktops/full-desktop-lib.nix: ${msg}";

  matches = re: s: builtins.isString s && builtins.match re s != null;

  # Values end up in tab-separated data files read by the apply program.
  plainText = s: !(lib.hasInfix "\t" s) && !(lib.hasInfix "\n" s);

  # Theme, icon and font names that profiles write into INI/XML files and
  # shell data. Rejects anything that would need quoting.
  checkName =
    what: s:
    if matches "[A-Za-z0-9][A-Za-z0-9 ._+-]*" s then
      s
    else
      fail "${what} ${builtins.toJSON s} is not a plain theme/font name";

  gvariantText = v: toString (lib.gvariant.mkValue v);

  gsetting =
    {
      schema,
      path,
      key,
      value,
      relocatable ? false,
    }:
    if !(matches "[A-Za-z][A-Za-z0-9.-]*" schema) then
      fail "invalid GSettings schema id ${builtins.toJSON schema}"
    else if !(matches "/([A-Za-z0-9.:-]+/)+" path) then
      fail "invalid dconf path ${builtins.toJSON path} for ${schema} (must start and end with /)"
    else if !(matches "[a-z0-9-]+" key) then
      fail "invalid GSettings key ${builtins.toJSON key} in ${schema}"
    else if value != null && !(plainText (gvariantText value)) then
      fail "the value of ${schema} ${key} contains a tab or a newline"
    else
      {
        kind = "gsettings";
        schema = if relocatable then "${schema}:${path}" else schema;
        inherit
          path
          key
          value
          ;
      };

  xfconf =
    {
      channel,
      property,
      type ? "string",
      value,
    }:
    if !(matches "[A-Za-z0-9_-]+" channel) then
      fail "invalid xfconf channel ${builtins.toJSON channel}"
    else if !(matches "(/[A-Za-z0-9_-]+)+" property) then
      fail "invalid xfconf property ${builtins.toJSON property} in channel ${channel}"
    else if
      !(builtins.elem type [
        "string"
        "bool"
        "int"
      ])
    then
      fail "unsupported xfconf type ${builtins.toJSON type} for ${channel} ${property}"
    else if !(builtins.isString value) || !(plainText value) || value == "" then
      fail "the value of ${channel} ${property} must be a non-empty single-line string"
    else if
      type == "bool"
      && !(builtins.elem value [
        "true"
        "false"
      ])
    then
      fail "the bool value of ${channel} ${property} must be \"true\" or \"false\""
    else if type == "int" && !(matches "-?[0-9]+" value) then
      fail "the int value of ${channel} ${property} must be decimal digits"
    else
      {
        kind = "xfconf";
        inherit
          channel
          property
          type
          value
          ;
      };

  ofKind = kind: filter (e: e.kind == kind);

  entryId = e: if e.kind == "gsettings" then "${e.schema} ${e.key}" else "${e.channel} ${e.property}";

  checkUnique =
    what: entries:
    let
      ids = map entryId entries;
      dups = lib.unique (filter (i: lib.count (j: j == i) ids > 1) ids);
    in
    if dups == [ ] then
      entries
    else
      fail "${what}: settings listed twice: ${concatStringsSep ", " dups}";

  gsettingsLine =
    e: "${e.schema}\t${e.key}\t${if e.value == null then "@upstream" else gvariantText e.value}\n";

  xfconfLine = e: "${e.channel}\t${e.property}\t${e.type}\t${e.value}\n";

  dconfDir = path: lib.removeSuffix "/" (lib.removePrefix "/" path);

  dconfDatabase =
    entries:
    let
      valued = filter (e: e.value != null) (ofKind "gsettings" (checkUnique "dconf database" entries));
      byDir = lib.groupBy (e: dconfDir e.path) valued;
    in
    {
      settings = lib.mapAttrs (
        _: es: builtins.listToAttrs (map (e: lib.nameValuePair e.key e.value) es)
      ) byDir;
    };

  xmlEscape =
    lib.replaceStrings
      [
        "&"
        "<"
        ">"
        "\""
      ]
      [
        "&amp;"
        "&lt;"
        "&gt;"
        "&quot;"
      ];

  # Nested <property> elements for one channel. Every entry carries the
  # remaining path components in `parts`.
  renderProperties =
    indent: entries:
    let
      groups = lib.groupBy (e: builtins.head e.parts) entries;
      renderGroup =
        name: es:
        let
          leaves = filter (e: builtins.length e.parts == 1) es;
          inner = filter (e: builtins.length e.parts > 1) es;
        in
        if leaves != [ ] && inner != [ ] then
          fail "xfconf property ${name} is used both as a value and as a parent"
        else if leaves != [ ] then
          let
            e = builtins.head leaves;
          in
          ''${indent}<property name="${name}" type="${e.type}" value="${xmlEscape e.value}"/>''
        else
          concatStringsSep "\n" [
            ''${indent}<property name="${name}" type="empty">''
            (renderProperties "${indent}  " (map (e: e // { parts = builtins.tail e.parts; }) inner))
            "${indent}</property>"
          ];
    in
    concatStringsSep "\n" (lib.mapAttrsToList renderGroup groups);

  xfconfChannels =
    entries:
    let
      xs = ofKind "xfconf" (checkUnique "xfconf defaults" entries);
      byChannel = lib.groupBy (e: e.channel) xs;
    in
    lib.mapAttrs (channel: es: ''
      <?xml version="1.0" encoding="UTF-8"?>
      <!-- Rot ${cfg.appearance.palette} ${systemMode} defaults; user settings in ~/.config/xfce4 take precedence. -->
      <channel name="${channel}" version="1.0">
      ${renderProperties "  " (
        map (e: e // { parts = filter (p: p != "") (lib.splitString "/" e.property); }) es
      )}
      </channel>
    '') byChannel;

  # Compiled schemas of the packages a profile writes to, for build-time
  # validation and as a fallback for sessions whose environment does not
  # carry those schemas.
  mkSchemaDir =
    name: packages:
    pkgs.runCommandLocal "rot-desktop-${name}-gsettings-schemas" { } ''
      mkdir -p "$out"
      for dir in ${escapeShellArgs (map pkgs.glib.getSchemaPath packages)}; do
        if [ ! -d "$dir" ]; then
          echo "rot-desktop-${name}: $dir does not exist; the package ships no GSettings schemas" >&2
          exit 1
        fi
        find "$dir" -maxdepth 1 \( -name '*.gschema.xml' -o -name '*.enums.xml' \) \
          -exec cp --no-preserve=mode {} "$out/" \;
      done
      ${pkgs.glib.dev}/bin/glib-compile-schemas "$out"
    '';

  mkTree =
    {
      name,
      settings,
      files ? (_: { }),
      schemaPackages ? [ ],
    }:
    let
      entriesFor = mode: checkUnique "${name} ${mode}" (settings mode);
      gEntries = mode: ofKind "gsettings" (entriesFor mode);
      xEntries = mode: ofKind "xfconf" (entriesFor mode);
      usesGsettings = lib.any (mode: gEntries mode != [ ]) modes;
      schemaDir = mkSchemaDir name schemaPackages;

      checkFile =
        mode: rel:
        if
          matches "[A-Za-z0-9._@+-]+(/[A-Za-z0-9._@+-]+)*" rel
          && !(builtins.elem rel [
            "gsettings.tsv"
            "xfconf.tsv"
          ])
        then
          rel
        else
          fail "${name}: invalid or reserved file name ${builtins.toJSON rel} for mode ${mode}";

      buildMode = mode: ''
        mkdir -p "$out/${mode}"
        printf '%s' ${escapeShellArg (concatMapStrings gsettingsLine (gEntries mode))} > "$out/${mode}/gsettings.tsv"
        printf '%s' ${escapeShellArg (concatMapStrings xfconfLine (xEntries mode))} > "$out/${mode}/xfconf.tsv"
        ${concatStringsSep "\n" (
          lib.mapAttrsToList (
            rel: src: "copy_file ${escapeShellArg "${src}"} ${escapeShellArg "${mode}/${checkFile mode rel}"}"
          ) (files mode)
        )}
        ${concatMapStrings (
          e:
          "check_gsetting ${escapeShellArg e.schema} ${escapeShellArg e.key} ${
            escapeShellArg (if e.value == null then "@upstream" else gvariantText e.value)
          }\n"
        ) (gEntries mode)}
      '';
    in
    if usesGsettings && schemaPackages == [ ] then
      fail "${name}: gsettings entries need `schemaPackages` that provide their schemas"
    else
      pkgs.runCommandLocal "rot-desktop-${name}"
        {
          passthru = {
            schemaDir = if usesGsettings then schemaDir else null;
            inherit theme;
          };
        }
        ''
          export HOME="$TMPDIR"

          copy_file() {
            local src="$1" dest="$out/$2"
            mkdir -p "$(dirname "$dest")"
            if [ -f "$src" ]; then
              install -m 0644 "$src" "$dest"
            else
              echo "rot-desktop-${name}: $src is not a regular file" >&2
              exit 1
            fi
          }

          ${lib.optionalString usesGsettings ''
            check_gsetting() {
              local schema="$1" key="$2" value="$3" keys
              if ! keys=$(GSETTINGS_SCHEMA_DIR=${schemaDir} ${lib.getExe' pkgs.glib "gsettings"} list-keys "$schema" 2>&1); then
                echo "rot-desktop-${name}: GSettings schema $schema is not provided by the schema packages: $keys" >&2
                exit 1
              fi
              if ! grep -qxF -- "$key" <<<"$keys"; then
                echo "rot-desktop-${name}: GSettings schema $schema has no key $key" >&2
                exit 1
              fi
              if [ "$value" != @upstream ] &&
                ! GSETTINGS_BACKEND=memory GSETTINGS_SCHEMA_DIR=${schemaDir} \
                  ${lib.getExe' pkgs.glib "gsettings"} set "$schema" "$key" "$value"; then
                echo "rot-desktop-${name}: $value is not a valid value for $schema $key" >&2
                exit 1
              fi
            }
          ''}

          ${concatMapStrings buildMode modes}
          ${concatMapStrings (m: "ln -s ${builtins.head modes} \"$out/${m}\"\n") (
            lib.subtractLists modes themeLib.modes
          )}
        '';

  # Packages removable through an upstream exclusion list that Rot keeps as
  # protected parts of the desktop (catalog `protected`). Compared by name,
  # as the upstream modules do (utils.removePackagesByName).
  protectedAssertions =
    {
      option,
      excluded,
      packages,
    }:
    map (p: {
      assertion = !(lib.any (x: lib.getName x == lib.getName p) excluded);
      message = ''
        rot.desktop = "${cfg.desktop}": ${lib.getName p} is a protected part of this desktop
        and cannot be listed in ${option}.
      '';
    }) packages;

  # rot.session.themeApply: /etc/rot/theme-apply <dark|light>.
  #
  # Applies the mode's settings to the running session, then retargets
  # ~/.local/state/rot/theme -> /etc/rot/theme/<mode> and records the applied
  # theme and mode in ~/.local/state/rot/applied. Needs no root, rebuild or
  # network. Exits non-zero with a message on stderr when the desktop's
  # session is not running in the caller's environment.
  mkApply =
    {
      name,
      label,
      desktopNames,
      tree,
      gnomeInterface ? false,
      runtimeInputs ? [ ],
      hook ? "",
    }:
    let
      schemaDir = tree.schemaDir;
    in
    pkgs.writeShellApplication {
      name = "rot-theme-apply-${name}";
      runtimeInputs = [
        pkgs.coreutils
        pkgs.gnugrep
        pkgs.glib
      ]
      ++ lib.optional gnomeInterface (themeLib.gsettingsApply look)
      ++ runtimeInputs;
      text = ''
        die() {
          echo "rot theme-apply (${label}): $*" >&2
          exit 1
        }

        warn() {
          echo "rot theme-apply (${label}): warning: $*" >&2
        }

        if [ "$#" -ne 1 ]; then
          echo "usage: theme-apply dark|light" >&2
          exit 2
        fi
        mode="$1"
        case "$mode" in
          dark | light) ;;
          *)
            echo "usage: theme-apply dark|light (got: $mode)" >&2
            exit 2
            ;;
        esac
        ${session.modeCheck}

        theme=${escapeShellArg theme}
        palette=${escapeShellArg cfg.appearance.palette}
        accent=${escapeShellArg cfg.appearance.accent}
        tree=${tree}
        dir="$tree/$mode"
        [ -d "$dir" ] || die "theme tree $dir is missing"
        [ -n "''${HOME:-}" ] || die "HOME is not set"

        # The desktop session must be the one running in this environment.
        in_session=false
        IFS=: read -r -a current_desktops <<<"''${XDG_CURRENT_DESKTOP:-}"
        for current in "''${current_desktops[@]}"; do
          for wanted in ${escapeShellArgs desktopNames}; do
            if [ "$current" = "$wanted" ]; then
              in_session=true
            fi
          done
        done
        if [ "$in_session" != true ]; then
          die "no running ${label} session here (XDG_CURRENT_DESKTOP=''${XDG_CURRENT_DESKTOP:-unset}); run this inside the ${label} session"
        fi
        if [ -z "''${WAYLAND_DISPLAY:-}" ] && [ -z "''${DISPLAY:-}" ]; then
          die "neither WAYLAND_DISPLAY nor DISPLAY is set; run this inside the ${label} session"
        fi
        if [ -z "''${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
          if [ -n "''${XDG_RUNTIME_DIR:-}" ] && [ -S "$XDG_RUNTIME_DIR/bus" ]; then
            export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
          else
            die "no D-Bus session bus; run this inside the ${label} session"
          fi
        fi
        if ! gdbus call --session --timeout 5 \
          --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
          --method org.freedesktop.DBus.GetId >/dev/null 2>&1; then
          die "the session bus at $DBUS_SESSION_BUS_ADDRESS is not reachable"
        fi

        # Write through dconf; without its GIO module gsettings would fall
        # back to a memory backend and change nothing.
        export GSETTINGS_BACKEND=dconf
        export GIO_EXTRA_MODULES="${pkgs.dconf.lib}/lib/gio/modules''${GIO_EXTRA_MODULES:+:$GIO_EXTRA_MODULES}"

        schema_fallback=${if schemaDir == null then "''" else escapeShellArg "${schemaDir}"}

        # gsettings for one schema: the session's own schemas (with its vendor
        # and NixOS overrides) when it has the schema, else Rot's compiled copy.
        gs_for() {
          local schema="$1"
          if gsettings list-keys "$schema" >/dev/null 2>&1; then
            gs=(gsettings)
          elif [ -n "$schema_fallback" ]; then
            gs=(env "GSETTINGS_SCHEMA_DIR=$schema_fallback''${GSETTINGS_SCHEMA_DIR:+:$GSETTINGS_SCHEMA_DIR}" gsettings)
          else
            gs=()
          fi
        }

        apply_gsettings() {
          local schema key value keys upstream now
          while IFS=$'\t' read -r schema key value; do
            [ -n "$schema" ] || continue
            gs_for "$schema"
            if [ "''${#gs[@]}" -eq 0 ] || ! keys=$("''${gs[@]}" list-keys "$schema" 2>/dev/null); then
              warn "GSettings schema $schema is not available; $key left unchanged"
              continue
            fi
            if ! grep -qxF -- "$key" <<<"$keys"; then
              warn "GSettings schema $schema has no key $key here; left unchanged"
              continue
            fi
            if [ "$value" = @upstream ]; then
              # Drop the user value, then pin the upstream default only if a
              # system database (the system mode's defaults) would differ.
              "''${gs[@]}" reset "$schema" "$key"
              upstream=$(GSETTINGS_BACKEND=memory "''${gs[@]}" get "$schema" "$key")
              now=$("''${gs[@]}" get "$schema" "$key")
              if [ "$now" != "$upstream" ]; then
                "''${gs[@]}" set "$schema" "$key" "$upstream"
              fi
            else
              "''${gs[@]}" set "$schema" "$key" "$value"
            fi
          done <"$dir/gsettings.tsv"
        }

        apply_xfconf() {
          local channel property type value
          while IFS=$'\t' read -r channel property type value; do
            [ -n "$channel" ] || continue
            if ! xfconf-query -c "$channel" -p "$property" -s "$value" 2>/dev/null; then
              xfconf-query -c "$channel" -p "$property" -n -t "$type" -s "$value" ||
                die "xfconf-query could not set $channel $property"
            fi
          done <"$dir/xfconf.tsv"
        }

        rot_desktop_hook() {
          ${if hook == "" then ":" else hook}
        }

        apply_gsettings
        if [ -s "$dir/xfconf.tsv" ]; then
          command -v xfconf-query >/dev/null || die "xfconf-query is not available"
          apply_xfconf
        fi
        ${lib.optionalString gnomeInterface ''
          rot-gsettings-apply "$mode"
        ''}

        # Retarget the user's active theme link (created at login by
        # systemd.user.tmpfiles). A non-link there is a user override: keep it.
        ${session.retargetFunction}
        state_dir="$HOME/.local/state/rot"
        rot_retarget "$state_dir/theme" "/etc/rot/theme/$mode" ||
          warn "the theme link was left unchanged"

        rot_desktop_hook

        tmp_record="$state_dir/.applied.$$"
        printf 'theme=%s\npalette=%s\naccent=%s\nmode=%s\n' "$theme" "$palette" "$accent" "$mode" >"$tmp_record"
        mv -f "$tmp_record" "$state_dir/applied"

        echo "Applied the $mode appearance to the running ${label} session."
      '';
    };
in
{
  inherit
    themeLib
    look
    tokens
    greeterBackground
    theme
    systemMode
    isNative
    modes
    names
    palette
    checkName
    gsetting
    xfconf
    mkTree
    dconfDatabase
    xfconfChannels
    protectedAssertions
    mkApply
    ;
}
