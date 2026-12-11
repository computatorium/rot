# bspwm: binary space partitioning X11 window manager, with sxhkd for keys
# and polybar as the status bar.
#
# The shared lean X11 session (common/lean-x11.nix) provides LightDM, the
# terminal, launcher, notifications, locking, screenshots, portals and the
# theme mechanism. This module adds the generated bspwmrc and sxhkdrc (passed
# with -c by the upstream module), the polybar configuration and the theme
# file
#
#   ~/.local/state/rot/theme/polybar-colors.ini   bar colours and font
#
# Border colours are set by rot-bspwm-colors from colors.sh. `rot theme`
# retargets the link, sets the border colours again and sends polybar
# SIGUSR1, which makes it re-read its configuration.
#
# polybar rather than lemonbar: lemonbar only draws what a separate feeder
# loop prints, so workspaces, network, audio, battery and the tray would each
# need hand-written polling scripts (and lemonbar has no tray); polybar
# implements them natively (bspwm IPC, netlink, sysfs, XEmbed tray) in one
# process with click actions.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib)
    concatStringsSep
    mkIf
    optionalString
    optionals
    ;

  cfg = config.rot;
  c = cfg.session.x11.commands;
  laptop = cfg.hardware.laptop;
  ppd = config.services.power-profiles-daemon.enable;
  bspwm = config.services.xserver.windowManager.bspwm.package;
  bspc = "${bspwm}/bin/bspc";
  systemctl = "${config.systemd.package}/bin/systemctl";

  colors = pkgs.writeShellApplication {
    name = "rot-bspwm-colors";
    runtimeInputs = [ bspwm ];
    excludeShellChecks = [ "SC2154" ];
    text = ''
      # Window border colours from the active theme. The native theme keeps
      # bspwm's own defaults.
      # shellcheck source=/dev/null
      . "$(${c.themeFile} colors.sh)"
      if [ "''${ROT_THEME:-native}" = native ]; then
        exit 0
      fi
      bspc config normal_border_color "#$ROT_SEPARATOR"
      bspc config active_border_color "#$ROT_UNFOCUSED"
      bspc config focused_border_color "#$ROT_FOCUSED"
      bspc config presel_feedback_color "#$ROT_MUTED"
    '';
  };

  bspwmrc = pkgs.writeShellScript "rot-bspwmrc" ''
    # Rot bspwm session (modules/desktops/bspwm.nix). Run by bspwm at start
    # and again after `bspc wm -r`.
    ${bspc} monitor -d 1 2 3 4 5 6 7 8 9

    ${bspc} config border_width 1
    ${bspc} config window_gap 6
    ${bspc} config split_ratio 0.52
    ${bspc} config single_monocle false
    ${bspc} config borderless_monocle true
    ${bspc} config gapless_monocle true
    ${bspc} config focus_follows_pointer true
    ${bspc} config pointer_modifier mod4

    ${bspc} rule -r '*'
    ${bspc} rule -a Arandr state=floating
    ${bspc} rule -a Pavucontrol state=floating
    ${bspc} rule -a Nm-connection-editor state=floating
    ${bspc} rule -a Blueman-manager state=floating

    ${colors}/bin/rot-bspwm-colors
    ${systemctl} --user start rot-polybar.service
  '';

  key = keys: command: "${keys}\n\t${command}\n";

  sxhkdrc = concatStringsSep "\n" (
    [
      "# Rot bspwm key bindings (modules/desktops/bspwm.nix): the same set as the i3 and Sway profiles."
      ""
      "# Applications"
      (key "super + Return" c.terminal)
      (key "super + d" c.launcher)
    ]
    ++ optionals (c.browser != null) [ (key "super + b" c.browser) ]
    ++ optionals (c.files != null) [ (key "super + n" c.files) ]
    ++ [
      (key "super + p" c.displays)
      "# Session"
      (key "super + alt + l" c.lock)
      (key "super + shift + e" c.power)
      (key "super + shift + r" "${bspc} wm -r")
      (key "super + shift + c" "${pkgs.procps}/bin/pkill -USR1 -x sxhkd")
      "# Screenshots (selections act on key release so that slop can grab)"
      (key "Print" c.screenshotFull)
      (key "shift + @Print" c.screenshotArea)
      (key "super + shift + @s" c.screenshotArea)
      (key "ctrl + @Print" c.screenshotWindow)
      "# Media, brightness and display keys"
      (key "XF86AudioRaiseVolume" c.volumeUp)
      (key "XF86AudioLowerVolume" c.volumeDown)
      (key "XF86AudioMute" c.volumeMute)
      (key "XF86AudioMicMute" c.micMute)
      (key "XF86MonBrightnessUp" c.brightnessUp)
      (key "XF86MonBrightnessDown" c.brightnessDown)
      (key "{XF86AudioPlay,XF86AudioPause}" c.mediaPlay)
      (key "XF86AudioNext" c.mediaNext)
      (key "XF86AudioPrev" c.mediaPrevious)
      (key "XF86Display" c.displays)
      "# Windows"
      (key "super + shift + q" "${bspc} node -c")
      (key "super + {_,shift + }{h,j,k,l}" "${bspc} node -{f,s} {west,south,north,east}")
      (key "super + {_,shift + }{Left,Down,Up,Right}" "${bspc} node -{f,s} {west,south,north,east}")
      (key "super + f" "${bspc} node -t ~fullscreen")
      (key "super + shift + space" "${bspc} node -t ~floating")
      (key "super + space" "${bspc} desktop -l next")
      (key "super + e" "${bspc} node @parent -R 90")
      (key "super + ctrl + {Left,Down,Up,Right}" "${bspc} node -z {left -20 0,bottom 0 20,top 0 -20,right 20 0}")
      (key "super + ctrl + shift + {Left,Down,Up,Right}" "${bspc} node -z {right -20 0,top 0 20,bottom 0 -20,left 20 0}")
      "# Desktops"
      (key "super + {_,shift + }{1-9}" "${bspc} {desktop -f,node -d} '^{1-9}'")
    ]
  );

  # --- polybar -----------------------------------------------------------
  rightModules =
    [
      "network-wired"
      "network-wireless"
      "audio"
    ]
    ++ optionals laptop [
      "backlight"
      "battery"
    ]
    ++ optionals ppd [ "power-profile" ]
    ++ [
      "tray"
      "date"
      "power"
    ];

  action = command: label: "%{A1:${command}:}${label}%{A}";

  polybarDpi =
    let
      display = cfg.hardware.internalDisplay;
    in
    if display == null then 96 else builtins.floor (96 * display.scale + 0.5);

  polybarConfig = pkgs.writeText "rot-polybar.ini" ''
    ; Rot status bar for bspwm (modules/desktops/bspwm.nix).
    ; Colours and font: $ROT_POLYBAR_COLORS, set by rot-polybar to
    ; ~/.local/state/rot/theme/polybar-colors.ini.

    include-file = $ROT_POLYBAR_COLORS

    [settings]
    screenchange-reload = true

    [bar/rot]
    width = 100%
    ; Points at the server DPI (rot.hardware.internalDisplay), so the bar
    ; grows with the font and the panel's scale.
    height = ''${colors.height}
    dpi = ${toString polybarDpi}
    background = ''${colors.background}
    foreground = ''${colors.foreground}
    border-bottom-size = 1
    border-bottom-color = ''${colors.separator}
    line-size = 2
    padding-right = 1
    module-margin = 1
    separator = |
    separator-foreground = ''${colors.separator}
    font-0 = ''${colors.font}
    modules-left = bspwm
    modules-right = ${concatStringsSep " " rightModules}
    cursor-click = pointer
    enable-ipc = true
    wm-restack = bspwm

    [module/bspwm]
    type = internal/bspwm
    pin-workspaces = true
    enable-click = true
    enable-scroll = false
    label-focused = %name%
    label-focused-background = ''${colors.focused}
    label-focused-foreground = ''${colors.focused-text}
    label-focused-padding = 1
    label-occupied = %name%
    label-occupied-padding = 1
    label-urgent = %name%
    label-urgent-background = ''${colors.urgent}
    label-urgent-foreground = ''${colors.urgent-text}
    label-urgent-padding = 1
    label-empty =

    [module/network-wired]
    type = internal/network
    interface-type = wired
    interval = 3
    format-connected = ${action c.network "<label-connected>"}
    label-connected = ETH %local_ip%
    format-disconnected =

    [module/network-wireless]
    type = internal/network
    interface-type = wireless
    interval = 3
    format-connected = ${action c.network "<label-connected>"}
    label-connected = WLAN %essid% %signal%%
    format-disconnected = ${action c.network "<label-disconnected>"}
    label-disconnected = WLAN down
    label-disconnected-foreground = ''${colors.muted}

    [module/audio]
    type = custom/script
    exec = ${c.volume} get
    interval = 2
    click-left = ${c.audio}
    click-right = ${c.volumeMute}
    scroll-up = ${c.volumeUp}
    scroll-down = ${c.volumeDown}
    ${optionalString laptop ''

      [module/backlight]
      type = internal/backlight
      enable-scroll = true
      format = ${action c.displays "<label>"}
      label = BRT %percentage%%

      [module/battery]
      type = internal/battery
      battery = ''${env:ROT_BATTERY:BAT0}
      adapter = ''${env:ROT_ADAPTER:AC}
      full-at = 99
      poll-interval = 5
      format-charging = <label-charging>
      format-discharging = <label-discharging>
      format-full = <label-full>
      label-charging = BAT %percentage%% +
      label-discharging = BAT %percentage%%
      label-full = BAT full
    ''}${optionalString ppd ''

      [module/power-profile]
      type = custom/script
      exec = ${c.powerProfile} get
      interval = 10
      label = PROFILE %output%
      click-left = ${c.powerProfile} next
    ''}
    [module/tray]
    type = internal/tray
    tray-spacing = 4
    tray-size = 66%
    tray-background = ''${colors.background}

    [module/date]
    type = internal/date
    interval = 5
    date = %a %d %b
    time = %H:%M
    label = %date%  %time%

    [module/power]
    type = custom/text
    format = POWER
    click-left = ${c.power}
  '';

  polybarLauncher = pkgs.writeShellApplication {
    name = "rot-polybar";
    runtimeInputs = [
      pkgs.coreutils
      pkgs.polybar
    ];
    text = ''
      # internal/battery needs the sysfs names; Apple silicon and some
      # laptops do not use BAT0/AC.
      battery=""
      adapter=""
      for dir in /sys/class/power_supply/*; do
        [ -e "$dir/type" ] || continue
        case "$(cat "$dir/type")" in
          Battery)
            if [ -z "$battery" ] && [ "$(cat "$dir/scope" 2>/dev/null || echo System)" = System ]; then
              battery=''${dir##*/}
            fi
            ;;
          Mains)
            if [ -z "$adapter" ]; then
              adapter=''${dir##*/}
            fi
            ;;
        esac
      done
      export ROT_BATTERY="''${battery:-BAT0}"
      export ROT_ADAPTER="''${adapter:-AC}"
      # The user's link (stable across mode switches), else the system tree.
      ROT_POLYBAR_COLORS="$(${c.themeFile} polybar-colors.ini)"
      export ROT_POLYBAR_COLORS
      exec polybar --config=${polybarConfig} rot
    '';
  };
in
{
  config = mkIf (cfg.desktop == "bspwm") {
    services.xserver.windowManager.bspwm = {
      enable = true;
      configFile = bspwmrc;
      sxhkd.configFile = pkgs.writeText "rot-sxhkdrc" sxhkdrc;
    };

    # Started by bspwmrc once bspwm runs (polybar needs the bspwm socket);
    # stopped with the session.
    systemd.user.services.rot-polybar = {
      description = "Status bar for the Rot bspwm session";
      partOf = [ "graphical-session.target" ];
      serviceConfig = {
        ExecStart = "${polybarLauncher}/bin/rot-polybar";
        Restart = "on-failure";
        RestartSec = 2;
      };
    };

    rot.session.x11 = {
      windowManager = "bspwm";
      themeFiles."polybar-colors.ini" = {
        template = builtins.readFile ../../themes/polybar/colors.ini.in;
        native = builtins.readFile ../../themes/polybar/native-colors.ini;
      };
      isRunning = "${bspc} query -M";
      reload = ''
        ${colors}/bin/rot-bspwm-colors
        if ${systemctl} --user --quiet is-active rot-polybar.service; then
          ${systemctl} --user kill --kill-whom=main --signal=SIGUSR1 rot-polybar.service
        else
          ${systemctl} --user start rot-polybar.service
        fi
      '';
      logout = "${bspc} quit";
    };
  };
}
