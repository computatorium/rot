# LXQt: the upstream LXQt module on X11 with Openbox, SDDM (X11 greeter),
# LXQt's portals (LXQt + GTK) and the native LXQt applications. LXQt stays
# on X11: the pinned module registers only the X11 `lxqt` session.
#
# Appearance adapter. LXQt reads its settings with QSettings, which merges
# ~/.config/lxqt/*.conf over every XDG config directory key by key, so Rot
# ships partial system files:
#
#   /etc/xdg/lxqt/lxqt.conf      LXQt theme, icon theme, Qt font and the
#                                colour palette (rot-qt-colors' LXQt palette)
#   /etc/xdg/lxqt/session.conf   window_manager=openbox (otherwise LXQt asks
#                                at the first login)
#   /etc/xdg/openbox/rc.xml      Openbox's own rc.xml with the Rot border
#                                theme (rot-gtk-theme openbox-3)
#   /etc/xdg/qterminal.org/qterminal.ini
#                                QTerminal's colour scheme (Rot-Dark or
#                                Rot-Light from rot-qt-colors) and font
#
# LXQt has no command-line interface for appearance. /etc/rot/theme-apply
# therefore edits the same keys in place in the user's files, as LXQt's own
# Appearance settings do, and keeps every other key and comment:
#
#   ~/.config/lxqt/lxqt.conf            theme, icons, font, palette (LXQt and
#                                       its Qt platform plugin reload it live)
#   ~/.config/gtk-{3,4}.0/settings.ini  GTK theme, icons, prefer-dark
#   ~/.config/openbox/rc.xml            <theme><name>, then openbox --reconfigure
#   ~/.config/qterminal.org/qterminal.ini
#                                       colorScheme (QTerminal writes every
#                                       setting there on exit and reloads the
#                                       file live)
#
# and sets the shared org.gnome.desktop.interface keys (the GTK portal's
# color-scheme). `native` uses LXQt's own themes: Clearlooks with Breeze icons
# (light) and the LXQt "dark" theme and palette with Breeze Dark (dark), and
# QTerminal's own default scheme (Linux). The Qt and QTerminal fonts follow
# rot.appearance.fonts with either theme.
#
# GTK system defaults for this X11 session come from the shared appearance
# module's /etc/xdg/gtk-{3,4}.0/settings.ini.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;
  full = import ./full-desktop-lib.nix { inherit config lib pkgs; };
  inherit (full)
    theme
    isNative
    systemMode
    themeLib
    ;
  inherit (lib) escapeShellArg;

  excluded = config.environment.lxqt.excludePackages;
  lxqtThemes = pkgs.lxqt.lxqt-themes;
  inherit (full.look) fonts;

  # Upstream LXQt values (lxqt-session's lxqt.conf, lxqt-themes palettes).
  nativeLxqtConf =
    mode:
    let
      dark = mode == "dark";
      paletteName = if dark then "Dark" else "Clearlooks";
      general = ''
        [General]
        theme=${if dark then "dark" else "Clearlooks"}
        icon_theme=${if dark then "breeze-dark" else "breeze"}
        palette_override=true

        [Qt]
        font="${full.checkName "font" fonts.font},${toString fonts.fontSize},-1,5,50,0,0,0,0,0"

      '';
    in
    pkgs.runCommandLocal "rot-lxqt-native-${mode}.conf" { } ''
      palette=${lxqtThemes}/share/lxqt/palettes/${paletteName}
      if [ ! -f "$palette" ]; then
        echo "rot-lxqt: lxqt-themes has no palette ${paletteName} at $palette" >&2
        exit 1
      fi
      { printf '%s' ${escapeShellArg general}; cat "$palette"; } >"$out"
    '';

  themeTree = themeLib.mkThemeTree full.look {
    name = "lxqt";
    templates = {
      "lxqt-general.conf" = ../../themes/lxqt/lxqt.conf.in;
      "sddm-maya.conf" = ../../themes/lxqt/sddm-maya.conf.in;
    };
    native = {
      "lxqt.conf" = {
        dark = nativeLxqtConf "dark";
        light = nativeLxqtConf "light";
      };
    };
  };

  # Complete lxqt.conf fragment for a mode: the rendered template followed by
  # the Rot LXQt palette.
  lxqtConf =
    mode:
    if isNative then
      "${themeTree}/${mode}/lxqt.conf"
    else
      let
        qtColors = cfg.packages.rot-qt-colors.override { appearance = cfg.appearance; };
        palette = "${qtColors}/share/lxqt/palettes/${(full.names mode).qtColors}";
      in
      pkgs.runCommandLocal "rot-lxqt-${theme}-${mode}.conf" { } ''
        if [ ! -f ${escapeShellArg palette} ]; then
          echo "rot-lxqt: rot-qt-colors has no LXQt palette at ${palette}" >&2
          exit 1
        fi
        { cat ${themeTree}/${mode}/lxqt-general.conf; echo; cat ${escapeShellArg palette}; } >"$out"
      '';

  gtkTheme =
    mode: if isNative then "Adwaita" else full.checkName "GTK theme" (full.names mode).gtkTheme;
  gtkIcons =
    mode:
    if isNative then
      (if mode == "dark" then "breeze-dark" else "breeze")
    else
      full.checkName "icon theme" (full.names mode).iconTheme;

  gtkSettings =
    mode:
    pkgs.writeText "rot-lxqt-gtk-${mode}.ini" ''
      [Settings]
      gtk-theme-name=${gtkTheme mode}
      gtk-icon-theme-name=${gtkIcons mode}
      gtk-application-prefer-dark-theme=${if mode == "dark" then "true" else "false"}
    '';

  # QTerminal keeps its settings in [General].
  qterminalScheme =
    mode:
    pkgs.writeText "rot-qterminal-${mode}.ini" ''
      [General]
      colorScheme=${if isNative then "Linux" else (full.names mode).qtColors}
    '';

  qterminalSystem = pkgs.writeText "rot-qterminal.ini" ''
    [General]
    colorScheme=${if isNative then "Linux" else (full.names systemMode).qtColors}
    fontFamily=${full.checkName "monospace font" fonts.monoFont}
    fontSize=${toString fonts.fontSize}
  '';

  openboxTheme = mode: if isNative then "Clearlooks" else (full.names mode).gtkTheme;

  # Merge the keys of an INI fragment (first file) into an INI file (second
  # file): replace keys in their section, append missing keys to their
  # section and missing sections at the end; keep everything else.
  iniMerge = pkgs.writeText "rot-ini-merge.awk" ''
    function trim(s) { gsub(/^[ \t]+|[ \t]+$/, "", s); return s }
    function keyof(s) { return trim(substr(s, 1, index(s, "=") - 1)) }
    function header(s) { return s ~ /^[ \t]*\[.*\][ \t]*$/ }
    function setting(s) { return s ~ /=/ && s !~ /^[ \t]*[;#]/ }
    function flush(sec,    i) {
      for (i = 1; i <= n; i++)
        if (dsec[i] == sec && !done[i]) { print dline[i]; done[i] = 1 }
    }
    function blanklines() { for (; blanks > 0; blanks--) print "" }
    NR != FNR && FNR == 1 { cur = ""; intarget = 1 }
    NR == FNR {
      if (header($0)) {
        cur = trim($0)
        if (!(cur in known)) { known[cur] = 1; order[++ns] = cur }
      } else if (setting($0)) {
        n++; dsec[n] = cur; dline[n] = $0; idx[cur SUBSEP keyof($0)] = n
      }
      next
    }
    /^[ \t]*$/ { blanks++; next }
    header($0) { flush(cur); blanklines(); cur = trim($0); seen[cur] = 1; print; next }
    { blanklines() }
    setting($0) && ((cur SUBSEP keyof($0)) in idx) {
      i = idx[cur SUBSEP keyof($0)]
      if (!done[i]) { print dline[i]; done[i] = 1 }
      next
    }
    { print }
    END {
      if (!intarget) cur = ""
      flush(cur)
      blanklines()
      for (s = 1; s <= ns; s++)
        if (!(order[s] in seen)) { if (intarget) print ""; print order[s]; flush(order[s]) }
    }
  '';

  # Openbox rc.xml: with -v set=NAME replace the theme name, otherwise print
  # it. Exits 3 when the file has no <theme><name>.
  openboxThemeAwk = pkgs.writeText "rot-openbox-theme.awk" ''
    /<theme>/ { intheme = 1 }
    intheme && !done && /<name>[^<]*<\/name>/ {
      if (set != "") {
        sub(/<name>[^<]*<\/name>/, "<name>" set "</name>")
      } else {
        s = $0; sub(/.*<name>/, "", s); sub(/<\/name>.*/, "", s); print s
      }
      done = 1
    }
    /<\/theme>/ { intheme = 0 }
    set != "" { print }
    END { if (!done) exit 3 }
  '';

  openboxSystemRc = pkgs.runCommandLocal "rot-openbox-rc.xml" { } ''
    ${pkgs.gawk}/bin/awk -v set=${escapeShellArg (openboxTheme systemMode)} \
      -f ${openboxThemeAwk} ${pkgs.openbox}/etc/xdg/openbox/rc.xml >"$out" || {
      echo "rot-lxqt: could not set the theme in Openbox's rc.xml" >&2
      exit 1
    }
  '';

  sddmMaya = pkgs.runCommandLocal "rot-sddm-maya-${theme}" { } ''
    install -D -m 0644 ${themeTree}/${systemMode}/sddm-maya.conf \
      "$out/share/sddm/themes/maya/theme.conf.user"
  '';

  tree = full.mkTree {
    name = "lxqt-${theme}";
    settings = _: [ ];
    files = mode: {
      "lxqt.conf" = lxqtConf mode;
      "gtk-settings.ini" = gtkSettings mode;
      "openbox-theme" = pkgs.writeText "rot-openbox-theme-${mode}" (openboxTheme mode);
      "qterminal.ini" = qterminalScheme mode;
    };
  };
in
{
  config = lib.mkIf (cfg.desktop == "lxqt") (
    lib.mkMerge [
      {
        services.xserver.enable = true;
        services.xserver.desktopManager.lxqt.enable = true;
        services.displayManager.sddm.enable = true;
        services.displayManager.defaultSession = "lxqt";

        # A Secret service for applications; unlocked at login through the
        # `login` PAM stack that SDDM includes.
        services.gnome.gnome-keyring.enable = lib.mkDefault true;
        xdg.portal.config.lxqt."org.freedesktop.impl.portal.Secret" =
          lib.mkIf config.services.gnome.gnome-keyring.enable
            [ "gnome-keyring" ];

        assertions = [
          {
            assertion = !config.services.displayManager.sddm.wayland.enable;
            message = ''
              rot.desktop = "lxqt" runs the X11 LXQt session; the SDDM greeter must run on X11
              (services.displayManager.sddm.wayland.enable = false).
            '';
          }
        ]
        ++ full.protectedAssertions {
          option = "environment.lxqt.excludePackages";
          inherit excluded;
          packages = [ pkgs.lxqt.qterminal ];
        };

        environment.etc = {
          "xdg/lxqt/lxqt.conf".source = lxqtConf systemMode;
          "xdg/lxqt/session.conf".text = ''
            [General]
            window_manager=openbox
          '';
          "xdg/qterminal.org/qterminal.ini".source = qterminalSystem;
          "rot/theme".source = tree;
        };

        rot.session.themeApply = full.mkApply {
          name = "lxqt";
          label = "LXQt";
          desktopNames = [ "LXQt" ];
          inherit tree;
          gnomeInterface = true;
          runtimeInputs = [ pkgs.gawk ];
          hook = ''
            config_home="''${XDG_CONFIG_HOME:-$HOME/.config}"

            # Set the fragment's keys in an INI file, atomically.
            merge_ini() {
              local fragment="$1" target="$2" tmp
              mkdir -p "$(dirname "$target")"
              tmp="$(dirname "$target")/.$(basename "$target").rot.$$"
              if [ -f "$target" ]; then
                awk -f ${iniMerge} "$fragment" "$target" >"$tmp"
              else
                cat "$fragment" >"$tmp"
              fi
              mv -f "$tmp" "$target"
            }

            merge_ini "$dir/lxqt.conf" "$config_home/lxqt/lxqt.conf"
            merge_ini "$dir/gtk-settings.ini" "$config_home/gtk-3.0/settings.ini"
            merge_ini "$dir/gtk-settings.ini" "$config_home/gtk-4.0/settings.ini"
            merge_ini "$dir/qterminal.ini" "$config_home/qterminal.org/qterminal.ini"

            # Openbox: edit the user's rc.xml; create it from the system file
            # only when the wanted theme differs from the system default.
            wanted=$(cat "$dir/openbox-theme")
            user_rc="$config_home/openbox/rc.xml"
            system_rc=/etc/xdg/openbox/rc.xml
            [ -f "$system_rc" ] || system_rc=${pkgs.openbox}/etc/xdg/openbox/rc.xml
            if [ ! -f "$user_rc" ]; then
              system_theme=$(awk -f ${openboxThemeAwk} "$system_rc" || true)
              if [ "$system_theme" != "$wanted" ]; then
                mkdir -p "$(dirname "$user_rc")"
                cp "$system_rc" "$user_rc"
                chmod u+w "$user_rc"
              fi
            fi
            if [ -f "$user_rc" ]; then
              tmp="$(dirname "$user_rc")/.rc.xml.rot.$$"
              if awk -v set="$wanted" -f ${openboxThemeAwk} "$user_rc" >"$tmp"; then
                mv -f "$tmp" "$user_rc"
              else
                rm -f "$tmp"
                warn "$user_rc has no <theme><name>; Openbox theme left unchanged"
              fi
            fi
            if ! ${pkgs.openbox}/bin/openbox --reconfigure >/dev/null 2>&1; then
              warn "Openbox did not reload; the window borders change at the next login"
            fi
          '';
        };
      }

      (lib.mkIf (!isNative) {
        # The Rot GTK theme and icons come from modules/appearance.
        environment.systemPackages = [ sddmMaya ];

        environment.etc."xdg/openbox/rc.xml".source = openboxSystemRc;

        services.displayManager.sddm.theme = "maya";
      })
    ]
  );
}
