# Shared lean X11 session for the i3, awesome, bspwm and Openbox profiles.
#
# Active when the selected desktop is a lean X11 profile in catalog.nix. The
# window-manager module (modules/desktops/<id>.nix) sets
# `rot.session.x11.windowManager`, adds its own theme files and says how to
# reload itself; everything else lives here:
#
#   Session    X server with libinput, LightDM with the GTK greeter as the
#              only login manager, the catalog session as default. The
#              session wrapper (NixOS) imports DISPLAY/XAUTHORITY into the
#              user manager and starts graphical-session.target (through
#              nixos-fake-graphical-session.target) before the window
#              manager; every service below is a user unit bound to it.
#   Programs   Alacritty (terminal), rofi (drun launcher, dmenu power menu),
#              dunst (notifications, D-Bus activated), i3lock-color with
#              xss-lock (locks on idle, on `loginctl lock-session` and before
#              suspend), maim + xclip (screenshots), xclip/xsel (clipboard),
#              arandr + autorandr (displays). The lid is handled by logind
#              (modules/hardware/laptop.nix).
#   Portals    xdg-desktop-portal-gtk for every interface, Secret through
#              gnome-keyring, routed by XDG_CURRENT_DESKTOP = <wm>.
#   Appearance A theme tree built with themes/lib.nix from the profile's and
#              the shared templates, linked at /etc/rot/theme; the user link
#              ~/.local/state/rot/theme selects the mode; the apply program
#              (rot.session.themeApply) switches it live.
#
# GTK light/dark on X11. GTK 3 applications take their theme, icon theme,
# cursor and font from XSETTINGS when a settings manager owns the screen, and
# re-read them live when they change. The rot-xsettingsd user service serves
# ~/.local/state/rot/theme/xsettingsd.conf; `rot theme` retargets the link
# and sends SIGHUP, so running GTK 3 windows switch between Rot and
# Rot-Dark (Adwaita/Adwaita-dark for the native theme) at once.
# GTK 4/libadwaita applications ignore XSETTINGS for the theme and follow
# org.gnome.desktop.interface color-scheme, which rot-gsettings-apply writes
# (dconf); xdg-desktop-portal-gtk also publishes it through the Settings
# portal for sandboxed applications. /etc/xdg/gtk-3.0/settings.ini
# (modules/appearance) remains the fallback for applications started before
# xsettingsd and for keys xsettingsd does not set.
#
# Program colours are read at run time from ~/.local/state/rot/theme/<file>,
# never from a store path, so a mode change needs only a reload:
#
#   alacritty.toml   imported through ~/.local/state/rot/alacritty.toml, a
#                    symlink kept in the real directory ~/.local/state/rot so
#                    that Alacritty's live reload sees it change (it watches
#                    the parent directory; a retargeted directory link would
#                    go unnoticed). A missing import is skipped by Alacritty
#                    (upstream colours).
#   rofi.rasi        passed with -theme by rot-x11-launcher/rot-x11-menu.
#   dunstrc          second -config of the dunst unit; dunst warns about and
#                    skips a missing file; `dunstctl reload` re-reads it.
#   xsettingsd.conf  xsettingsd exits if its file is missing, so the service
#                    falls back to /etc/rot/theme/<system mode>/ (see
#                    rot-x11-theme-file) and is restarted by the apply
#                    program when it had failed.
#   colors.sh        lock screen, root window and border colours for the
#                    helper scripts.
#
# The link is created at login by rot-x11-session-init (before the window
# manager starts) from the user's preference in
# $XDG_CONFIG_HOME/rot/appearance.conf, else the existing link, else
# rot.appearance.mode. Nothing is evaluated or downloaded at login.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib)
    concatStringsSep
    escapeShellArg
    mapAttrs
    mkDefault
    mkIf
    mkOption
    optionalString
    types
    ;

  cfg = config.rot;
  x = cfg.session.x11;
  catalog = import ../../../catalog.nix;
  d = catalog.desktops.${cfg.desktop};
  enabled = d.preset == "lean" && d.display == "x11" && !cfg.installer.enable;

  themeLib = import ../../../themes/lib.nix { inherit lib pkgs; };
  session = import ./session-lib.nix { inherit config lib pkgs; };
  inherit (cfg.appearance) mode;
  look = themeLib.look (cfg.appearance // { pixelScale = scale; });
  nativeLook = themeLib.look (cfg.appearance // { theme = "native"; });
  # What rot-gsettings-apply last applied, so a palette, accent or theme
  # change after a rebuild is applied again at the next login.
  appliedKey = lib.escapeShellArg "${cfg.appearance.theme} ${cfg.appearance.palette} ${cfg.appearance.accent}";

  wm = x.windowManager;
  stateDir = ''"$HOME/.local/state/rot"'';

  # --- Display scale -----------------------------------------------------
  # X11 has no per-output scale: the built-in panel's scale becomes the
  # server DPI (greeter, Xft.dpi for Alacritty/rofi/polybar) and the GTK
  # XSETTINGS (integer window scale, fonts for the fractional rest).
  round = v: builtins.floor (v + 0.5);
  display = cfg.hardware.internalDisplay;
  scale = if display == null then 1 else display.scale;
  windowScale = lib.max 1 (builtins.floor scale);
  # Font rendering (themes/lib.nix fontRendering) and, with a known panel,
  # its DPI and GTK window scale.
  dpiSettings =
    (themeLib.fontRendering display).xsettings
    + optionalString (display != null) ''
      Xft/DPI ${toString (round (96 * scale * 1024))}
      Gdk/WindowScalingFactor ${toString windowScale}
      Gdk/UnscaledDPI ${toString (round (96.0 * scale / windowScale * 1024))}
    '';

  nativeXsettings =
    m:
    let
      n = themeLib.names nativeLook m;
    in
    ''
      # Native XSETTINGS (${m}): GTK's own Adwaita theme and icons.
      Net/ThemeName "${n.gtkTheme}"
      Net/IconThemeName "${n.iconTheme}"
      Gtk/CursorThemeName "${n.cursorTheme}"
      Gtk/CursorThemeSize ${toString n.cursorSize}
      Gtk/FontName "${look.fonts.font} ${toString look.fonts.fontSize}"
    ''
    + dpiSettings;

  # --- Theme tree --------------------------------------------------------
  themeTree = themeLib.mkThemeTree look {
    name = "x11-${wm}";
    templates = mapAttrs (file: f: pkgs.writeText "rot-${wm}-${file}.in" f.template) x.themeFiles;
    native = mapAttrs (
      file: f:
      if builtins.isString f.native then
        pkgs.writeText "rot-${wm}-native-${file}" f.native
      else
        mapAttrs (m: text: pkgs.writeText "rot-${wm}-native-${m}-${file}" text) f.native
    ) x.themeFiles;
  };

  # --- Helper scripts ----------------------------------------------------
  # SC2154: the ROT_* colour variables come from the sourced colors.sh.
  script =
    name: runtimeInputs: text:
    pkgs.writeShellApplication {
      inherit name runtimeInputs text;
      excludeShellChecks = [ "SC2154" ];
    };

  themeFile = script "rot-x11-theme-file" [ ] ''
    # rot-x11-theme-file FILE [MODE]
    # Print the active theme file: the user's link when it resolves, else the
    # system tree for MODE (default: the system mode).
    if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
      echo "usage: rot-x11-theme-file FILE [dark|light]" >&2
      exit 2
    fi
    ${session.themeFileFunction}
    rot_theme_file "$@" || printf '%s\n' "/etc/rot/theme/${mode}/$1"
  '';

  sessionInit =
    script "rot-x11-session-init"
      [
        pkgs.coreutils
        pkgs.gnused
        pkgs.xsetroot
        pkgs.xrandr
        pkgs.autorandr
        (themeLib.gsettingsApply look)
        themeFile
      ]
      ''
        # Runs from the X session wrapper before the window manager starts.
        ${session.retargetFunction}
        state=${stateDir}
        mkdir -p "$state"

        pref=""
        conf="''${XDG_CONFIG_HOME:-$HOME/.config}/rot/appearance.conf"
        if [ -r "$conf" ]; then
          pref=$(sed -n 's/^[[:space:]]*mode[[:space:]]*=[[:space:]]*\([a-z]*\)[[:space:]]*$/\1/p' "$conf" | tail -n 1)
          case "$pref" in
            dark | light) ;;
            *) pref="" ;;
          esac
        fi

        current=""
        case "$(readlink "$state/theme" 2>/dev/null || true)" in
          /etc/rot/theme/dark) current=dark ;;
          /etc/rot/theme/light) current=light ;;
        esac

        mode="''${pref:-''${current:-${mode}}}"
        # A one-variant palette has only its own mode.
        case "$mode" in
          ${lib.concatStringsSep " | " look.modes}) ;;
          *) mode=${builtins.head look.modes} ;;
        esac
        rot_retarget "$state/theme" "/etc/rot/theme/$mode" || true
        rot_retarget "$state/alacritty.toml" theme/alacritty.toml || true

        # Per-user GTK/portal settings exist only once the user switched
        # modes (rot theme). Keep them in step with the active appearance and
        # mode, also after a rebuild changed rot.appearance.
        applied=$(cat "$state/gsettings-applied" 2>/dev/null || true)
        if { [ -n "$pref" ] || [ -n "$applied" ]; } && [ "$applied" != ${appliedKey}" $mode" ]; then
          if rot-gsettings-apply "$mode"; then
            printf '%s\n' ${appliedKey}" $mode" >"$state/gsettings-applied"
          else
            echo "rot-x11-session-init: could not apply GTK settings for $mode" >&2
          fi
        fi

        # shellcheck source=/dev/null
        . "$(rot-x11-theme-file colors.sh "$mode")"
        if [ "''${ROT_THEME:-native}" != native ]; then
          xsetroot -solid "#''${ROT_BACKGROUND:-000000}"
        fi
        xsetroot -cursor_name left_ptr

        # Lay out the connected outputs: a saved autorandr profile if one
        # matches, otherwise side by side. In the background, so that the
        # window manager does not wait for it; it follows RandR changes.
        autorandr --change --default horizontal >/dev/null 2>&1 &
      '';

  menu = script "rot-x11-menu" [ pkgs.rofi themeFile ] ''
    # dmenu-style menu in the session theme; extra arguments go to rofi.
    exec rofi -dmenu -i -theme "$(rot-x11-theme-file rofi.rasi)" "$@"
  '';

  launcher = script "rot-x11-launcher" [ pkgs.rofi themeFile ] ''
    # Application launcher: desktop entries with icons.
    # shellcheck source=/dev/null
    . "$(rot-x11-theme-file colors.sh)"
    exec rofi -show drun -modes drun -show-icons \
      -icon-theme "''${ROT_ICON_THEME:-Adwaita}" \
      -terminal ${pkgs.alacritty}/bin/alacritty \
      -drun-display-format '{name}' \
      -theme "$(rot-x11-theme-file rofi.rasi)" "$@"
  '';

  power = session.mkPowerMenu {
    menu = "${menu}/bin/rot-x11-menu -p Power -no-custom -l 5";
    lock = "${config.systemd.package}/bin/loginctl lock-session";
    inherit (x) logout;
  };

  lock = script "rot-x11-lock" [ pkgs.i3lock-color themeFile ] ''
    # Locker for xss-lock (--transfer-sleep-lock): stays in the foreground
    # while the screen is locked; i3lock-color releases the sleep delay lock
    # (XSS_SLEEP_LOCK_FD) once the screen is covered.
    # shellcheck source=/dev/null
    . "$(rot-x11-theme-file colors.sh)"
    common=(--nofork --ignore-empty-password --show-failed-attempts
      --pass-media-keys --pass-volume-keys --pass-screen-keys)
    if [ "''${ROT_THEME:-native}" = native ]; then
      exec i3lock-color "''${common[@]}" "$@"
    fi
    bg=$ROT_BACKGROUND
    font=$ROT_FONT
    exec i3lock-color "''${common[@]}" \
      --color="$bg" \
      --indicator --radius=64 --ring-width=4 --clock \
      --time-str="%H:%M" --date-str="%a %d %b" \
      --inside-color="''${bg}ff" --ring-color="''${ROT_UNFOCUSED}ff" \
      --line-color=00000000 --separator-color=00000000 \
      --keyhl-color="''${ROT_FOCUSED}ff" --bshl-color="''${ROT_MUTED}ff" \
      --insidever-color="''${bg}ff" --ringver-color="''${ROT_FOCUSED}ff" \
      --insidewrong-color="''${ROT_URGENT}ff" --ringwrong-color="''${ROT_URGENT}ff" \
      --time-color="''${ROT_TEXT}ff" --date-color="''${ROT_MUTED}ff" \
      --verif-color="''${ROT_TEXT}ff" --wrong-color="''${ROT_URGENT_TEXT}ff" \
      --layout-color="''${ROT_MUTED}ff" \
      --time-font="$font" --date-font="$font" --verif-font="$font" \
      --wrong-font="$font" --layout-font="$font" \
      --verif-text="Checking" --wrong-text="Wrong password" --noinput-text="No input" \
      "$@"
  '';

  screenshot =
    script "rot-x11-screenshot"
      (
        session.screenshotInputs
        ++ [
          pkgs.maim
          pkgs.xclip
          pkgs.xprop
          pkgs.gawk
          pkgs.libnotify
        ]
      )
      ''
        # rot-x11-screenshot full|area|window
        # Saves a PNG under the Pictures directory, copies it to the
        # clipboard and shows a notification. Cancelling an area selection
        # does nothing.
        ${session.screenshotFunction}
        what="''${1:-full}"
        case "$what" in
          full | area | window) ;;
          *)
            echo "usage: rot-x11-screenshot full|area|window" >&2
            exit 2
            ;;
        esac
        file=$(rot_screenshot_file)

        case "$what" in
          full) maim --hidecursor "$file" ;;
          area) maim --hidecursor --select "$file" || exit 0 ;;
          window)
            win=$(xprop -root _NET_ACTIVE_WINDOW | awk '{print $NF}')
            case "$win" in
              0x0 | "" | *[!0-9a-fx]*) maim --hidecursor "$file" ;;
              *) maim --hidecursor --window "$win" "$file" ;;
            esac
            ;;
        esac

        xclip -selection clipboard -t image/png -i "$file" >/dev/null 2>&1 ||
          echo "rot-x11-screenshot: could not copy to the clipboard" >&2
        notify-send --app-name=Screenshot --icon="$file" \
          "Screenshot saved" "$file (also copied to the clipboard)" || true
      '';

  volume = script "rot-x11-volume" [ pkgs.wireplumber pkgs.gawk ] ''
    # rot-x11-volume up|down|mute|mic-mute|get
    case "''${1:-get}" in
      up) wpctl set-volume --limit 1.0 @DEFAULT_AUDIO_SINK@ 5%+ ;;
      down) wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%- ;;
      mute) wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle ;;
      mic-mute) wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle ;;
      get)
        # "Volume: 0.45" or "Volume: 0.45 [MUTED]"
        if ! out=$(wpctl get-volume @DEFAULT_AUDIO_SINK@ 2>/dev/null); then
          echo "VOL n/a"
        elif [[ "$out" == *MUTED* ]]; then
          echo "VOL muted"
        else
          awk '{ printf "VOL %d%%\n", $2 * 100 + 0.5 }' <<<"$out"
        fi
        ;;
      *)
        echo "usage: rot-x11-volume up|down|mute|mic-mute|get" >&2
        exit 2
        ;;
    esac
  '';

  xsettingsdWrapper = script "rot-x11-xsettingsd" [ pkgs.xsettingsd themeFile ] ''
    # SIGHUP makes xsettingsd re-read the same path, i.e. the user's link.
    exec xsettingsd -c "$(rot-x11-theme-file xsettingsd.conf)"
  '';

  scripts = pkgs.symlinkJoin {
    name = "rot-x11-session";
    paths = [
      themeFile
      sessionInit
      menu
      launcher
      power
      lock
      screenshot
      volume
      session.powerProfile
      xsettingsdWrapper
    ];
  };

  bin = name: "${scripts}/bin/${name}";

  # --- Theme apply (rot theme) ---------------------------------------------
  themeApply = pkgs.writeShellApplication {
    name = "rot-theme-apply-${wm}";
    excludeShellChecks = [ "SC2154" ];
    runtimeInputs = [
      pkgs.coreutils
      pkgs.xsetroot
      config.systemd.package
      (themeLib.gsettingsApply look)
    ];
    text = ''
      ${session.retargetFunction}
      me=rot-theme-apply
      if [ "$#" -ne 1 ]; then
        echo "usage: $me dark|light" >&2
        exit 2
      fi
      mode="$1"
      case "$mode" in
        dark | light) ;;
        *)
          echo "usage: $me dark|light" >&2
          exit 2
          ;;
      esac
      ${session.modeCheck}

      wm_running() {
        ${x.isRunning}
      }

      reload_wm() {
        ${x.reload}
      }

      if [ -z "''${DISPLAY:-}" ]; then
        echo "$me: DISPLAY is not set; run this inside the ${wm} session" >&2
        exit 1
      fi
      if ! wm_running >/dev/null 2>&1; then
        echo "$me: ${wm} is not running on display $DISPLAY" >&2
        exit 1
      fi

      target="/etc/rot/theme/$mode"
      if [ ! -d "$target" ]; then
        echo "$me: $target does not exist" >&2
        exit 1
      fi

      state=${stateDir}
      mkdir -p "$state"
      rot_retarget "$state/theme" "$target"
      rot_retarget "$state/alacritty.toml" theme/alacritty.toml force

      rot-gsettings-apply "$mode"
      printf '%s\n' ${appliedKey}" $mode" >"$state/gsettings-applied"

      systemctl --user reload-or-restart rot-xsettingsd.service
      if systemctl --user --quiet is-active dunst.service; then
        systemctl --user reload dunst.service
      fi

      # shellcheck source=/dev/null
      . "$target/colors.sh"
      if [ "''${ROT_THEME:-native}" != native ]; then
        xsetroot -solid "#''${ROT_BACKGROUND:-000000}"
      fi

      if ! reload_wm; then
        echo "$me: switched to $mode, but ${wm} could not be reloaded" >&2
        exit 1
      fi
    '';
  };

  # --- Static configuration ---------------------------------------------
  alacrittyConfig = ''
    # Rot Alacritty defaults (modules/desktops/common/lean-x11.nix).
    #
    # Colours and font come from the active Rot theme through the import
    # below and follow `rot theme` live. A personal
    # ~/.config/alacritty/alacritty.toml replaces this file; add the same
    # import line there to keep following the session theme.

    [general]
    import = ["~/.local/state/rot/alacritty.toml"]
    live_config_reload = true

    [window]
    padding = { x = 6, y = 6 }
    dynamic_padding = true

    [scrolling]
    history = 10000

    [mouse]
    hide_when_typing = true
  '';

  dunstConfig = ''
    # Rot dunst defaults (modules/desktops/common/lean-x11.nix): behaviour
    # and geometry. Colours and font: ~/.local/state/rot/theme/dunstrc.
    # Personal overrides: ~/.config/dunst/dunstrc (read last).

    [global]
        monitor = 0
        follow = mouse
        origin = top-right
        offset = (12, 36)
        width = 340
        notification_limit = 5
        gap_size = 6
        padding = 10
        horizontal_padding = 12
        text_icon_padding = 12
        frame_width = 1
        corner_radius = 0
        separator_height = 1
        sort = yes
        idle_threshold = 120
        markup = full
        format = "<b>%s</b>\n%b"
        alignment = left
        vertical_alignment = center
        show_age_threshold = 60
        ellipsize = middle
        ignore_newline = no
        stack_duplicates = true
        hide_duplicate_count = false
        show_indicators = yes
        icon_position = left
        enable_recursive_icon_lookup = true
        min_icon_size = 32
        max_icon_size = 48
        sticky_history = yes
        history_length = 20
        dmenu = ${bin "rot-x11-menu"} -p Action
        browser = ${pkgs.xdg-utils}/bin/xdg-open
        always_run_script = true
        title = Dunst
        class = Dunst
        mouse_left_click = do_action, close_current
        mouse_middle_click = close_all
        mouse_right_click = close_current

    [urgency_low]
        timeout = 6

    [urgency_normal]
        timeout = 10

    [urgency_critical]
        timeout = 0
  '';

in
{
  options.rot.session.x11 = {
    windowManager = mkOption {
      type = types.strMatching "[a-z0-9-]+";
      internal = true;
      description = ''
        Window manager of the lean X11 profile, as a bare desktop name
        (`i3`): XDG_CURRENT_DESKTOP, the portal configuration
        (`<name>-portals.conf`) and the theme tree's name.
      '';
    };

    themeFiles = mkOption {
      type = types.attrsOf (
        types.submodule {
          options = {
            template = mkOption {
              type = types.str;
              description = "Template text with `@token@` placeholders, rendered for the Rot themes in both modes.";
            };
            native = mkOption {
              type = types.either types.str (types.attrsOf types.str);
              description = ''
                Text for the native theme: one text for both modes, or
                `{ dark = ...; light = ...; }`.
              '';
            };
          };
        }
      );
      default = { };
      internal = true;
      description = ''
        Files of the session theme tree (`/etc/rot/theme/<mode>/<file>`,
        read through `~/.local/state/rot/theme/<file>`). The shared module
        adds alacritty.toml, rofi.rasi, dunstrc, xsettingsd.conf and
        colors.sh; window-manager modules add their own.
      '';
    };

    isRunning = mkOption {
      type = types.str;
      internal = true;
      description = "Shell command that succeeds when the window manager runs on $DISPLAY.";
    };

    reload = mkOption {
      type = types.lines;
      internal = true;
      description = ''
        Shell commands run by the apply program after the theme link was
        retargeted: reload the window manager and its bar or panel.
      '';
    };

    logout = mkOption {
      type = types.str;
      internal = true;
      description = "Shell command that ends the session by exiting the window manager.";
    };

    commands = mkOption {
      type = types.attrsOf (types.nullOr types.str);
      readOnly = true;
      internal = true;
      description = ''
        Absolute commands shared by the window-manager configurations
        (key bindings, bar click actions). `browser` and `files` are null
        when their application group is disabled.
      '';
      default = {
        terminal = "${pkgs.alacritty}/bin/alacritty";
        launcher = bin "rot-x11-launcher";
        menu = bin "rot-x11-menu";
        power = bin "rot-power-menu";
        lock = "${config.systemd.package}/bin/loginctl lock-session";
        screenshotFull = "${bin "rot-x11-screenshot"} full";
        screenshotArea = "${bin "rot-x11-screenshot"} area";
        screenshotWindow = "${bin "rot-x11-screenshot"} window";
        volume = bin "rot-x11-volume";
        volumeUp = "${bin "rot-x11-volume"} up";
        volumeDown = "${bin "rot-x11-volume"} down";
        volumeMute = "${bin "rot-x11-volume"} mute";
        micMute = "${bin "rot-x11-volume"} mic-mute";
        brightnessUp = "${pkgs.brightnessctl}/bin/brightnessctl --quiet set 5%+";
        brightnessDown = "${pkgs.brightnessctl}/bin/brightnessctl --quiet set 5%-";
        mediaPlay = "${pkgs.playerctl}/bin/playerctl play-pause";
        mediaNext = "${pkgs.playerctl}/bin/playerctl next";
        mediaPrevious = "${pkgs.playerctl}/bin/playerctl previous";
        powerProfile = bin "rot-power-profile";
        displays = "${pkgs.arandr}/bin/arandr";
        network = "${pkgs.networkmanagerapplet}/bin/nm-connection-editor";
        audio = "${pkgs.pavucontrol}/bin/pavucontrol";
        themeFile = bin "rot-x11-theme-file";
        # The enabled groups' default applications (their MIME defaults).
        browser =
          if session.groupApps.browser == null then null else session.launch session.groupApps.browser;
        files = if session.groupApps.files == null then null else session.launch session.groupApps.files;
      };
    };
  };

  config = mkIf enabled {
    rot.session.x11.themeFiles = {
      "alacritty.toml" = {
        template = builtins.readFile ../../../themes/alacritty/alacritty.toml.in;
        native = builtins.readFile ../../../themes/alacritty/native.toml;
      };
      "rofi.rasi" = {
        template = builtins.readFile ../../../themes/rofi/rofi.rasi.in;
        native = builtins.readFile ../../../themes/rofi/native.rasi;
      };
      "dunstrc" = {
        template = builtins.readFile ../../../themes/dunst/dunstrc.in;
        native = builtins.readFile ../../../themes/dunst/native.conf;
      };
      "xsettingsd.conf" = {
        template = builtins.readFile ../../../themes/x11/xsettingsd.conf.in + dpiSettings;
        native = {
          dark = nativeXsettings "dark";
          light = nativeXsettings "light";
        };
      };
      "colors.sh" = {
        template = builtins.readFile ../../../themes/x11/colors.sh.in;
        native = builtins.readFile ../../../themes/x11/native-colors.sh;
      };
    };

    environment.etc = {
      "rot/theme".source = themeTree;
      "xdg/alacritty/alacritty.toml".text = alacrittyConfig;
      "xdg/dunst/dunstrc".text = dunstConfig;
    };

    rot.session.themeApply = themeApply;

    # --- X server and login ---------------------------------------------
    services.xserver = {
      enable = true;
      # The X server module installs xterm by default; Alacritty is the
      # only terminal of these profiles.
      excludePackages = [ pkgs.xterm ];
      dpi = mkIf (display != null) (mkDefault (round (96 * scale)));

      # LightDM with the GTK greeter; its Rot appearance comes from
      # common/graphical.nix (shared with Xfce and MATE).
      displayManager.lightdm.enable = true;

      # Runs in the session wrapper after DISPLAY/XAUTHORITY were imported
      # into the user manager and before graphical-session.target and the
      # window manager start.
      displayManager.sessionCommands = ''
        # LightDM exports the session's DesktopNames, "none+${wm}";
        # xdg-desktop-portal rejects names with "+", so name the window
        # manager alone (routes ${wm}-portals.conf).
        export XDG_CURRENT_DESKTOP=${escapeShellArg wm}
        ${pkgs.dbus}/bin/dbus-update-activation-environment --systemd \
          DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XDG_SESSION_ID \
          XDG_SESSION_DESKTOP DESKTOP_SESSION XDG_DATA_DIRS XDG_CONFIG_DIRS PATH
        ${bin "rot-x11-session-init"} || true
      '';
    };

    services.libinput.enable = mkDefault true;
    services.displayManager.defaultSession = d.session;

    # --- Portals ------------------------------------------------------------
    # xdg.portal.enable comes from common/graphical.nix; the gnome-keyring
    # module adds its Secret portal.
    xdg.portal = {
      extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
      config.${wm} = {
        default = [ "gtk" ];
        "org.freedesktop.impl.portal.Secret" = [ "gnome-keyring" ];
      };
    };

    # --- Programs and services ----------------------------------------------
    environment.systemPackages = [
      scripts
      pkgs.alacritty
      pkgs.rofi
      pkgs.dunst
      pkgs.libnotify
      pkgs.maim
      pkgs.xclip
      pkgs.xsel
      pkgs.arandr
      pkgs.xprop
      pkgs.xrandr
      pkgs.xset
      pkgs.xsetroot
    ];

    # dunst ships its D-Bus activation file (SystemdService=dunst.service)
    # and user unit; the drop-in passes the Rot configuration files.
    services.dbus.packages = [ pkgs.dunst ];
    systemd.packages = [ pkgs.dunst ];
    systemd.user.services.dunst.serviceConfig.ExecStart = [
      ""
      (concatStringsSep " " [
        "${pkgs.dunst}/bin/dunst"
        "-config /etc/xdg/dunst/dunstrc"
        "-config %h/.local/state/rot/theme/dunstrc"
        "-config %h/.config/dunst/dunstrc"
      ])
    ];

    systemd.user.services.rot-xsettingsd = {
      description = "XSETTINGS daemon for the Rot X11 session";
      wantedBy = [ "graphical-session.target" ];
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session-pre.target" ];
      serviceConfig = {
        ExecStart = bin "rot-x11-xsettingsd";
        ExecReload = "${pkgs.coreutils}/bin/kill -HUP $MAINPID";
        Restart = "on-failure";
      };
    };

    programs.i3lock = {
      enable = true;
      package = pkgs.i3lock-color;
    };
    programs.xss-lock = {
      enable = true;
      lockerCommand = bin "rot-x11-lock";
      extraOptions = [ "--transfer-sleep-lock" ];
    };

    services.autorandr = {
      enable = true;
      defaultTarget = "horizontal";
    };
  };
}
