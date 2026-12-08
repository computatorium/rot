# Shared building blocks of the lean Wayland profiles (sway, hyprland, niri).
#
# Not a NixOS module. common/lean-wayland.nix and the three profiles import it
# with
#
#   wl = import ./common/wayland-lib.nix { inherit config lib pkgs; };
#
# so every helper they reference (rot-lock, rot-session, ...) is the same
# derivation, referenced by absolute store path from compositor configs and
# user units alike (user units do not inherit the login PATH).
#
#   wl.supported            whether rot.desktop is one of the lean Wayland profiles
#   wl.compositor           { name session } of the active profile
#   wl.sessionCtl           rot-session check|logout|reload|dpms-off|dpms-on|focused-output
#   wl.lock                 rot-lock: swaylock with the Rot theme (or the user's config)
#   wl.powerMenu            rot-power-menu (fuzzel), also a desktop entry
#   wl.screenshot           rot-screenshot screen|region
#   wl.mako                 rot-mako: mako with the Rot theme (or the user's config)
#   wl.themeFiles           { templates; native; } for foot, fuzzel, mako, swaylock
#   wl.mkThemeTree          themeLib.mkThemeTree with the shared files added
#   wl.mkThemeApply         the /etc/rot/theme-apply program of a profile
#   wl.mkWaybar             Waybar configuration, wrapper and user unit
#   wl.scaleString          output scale without trailing zeros ("2", "1.5")
#   wl.groupApps, wl.launch, wl.systemModeTheme, wl.userThemeLink
#                           from common/session-lib.nix
{
  config,
  lib,
  pkgs,
}:
let
  inherit (lib) escapeShellArg;

  cfg = config.rot;
  themeLib = import ../../../themes/lib.nix { inherit lib pkgs; };
  look = themeLib.look cfg.appearance;
  s = import ./session-lib.nix { inherit config lib pkgs; };
  inherit (s) themeFileFunction;

  systemctl = "${config.systemd.package}/bin/systemctl";
  jq = "${pkgs.jq}/bin/jq";

  # Shell snippet shared by the compositor back ends: picks a single socket
  # from a glob when the session variable is missing (for instance when
  # `rot theme` runs from an SSH login or a unit without the variable).
  pickSocket = ''
    runtime_dir=''${XDG_RUNTIME_DIR:-/run/user/$(id -u)}

    # pick_socket VAR GLOB...: sets VAR to the only existing socket among the
    # expanded globs; fails when there is none or more than one.
    pick_socket() {
      local var="$1"
      shift
      local found=() s
      shopt -s nullglob
      for s in "$@"; do
        if [ -S "$s" ]; then
          found+=("$s")
        fi
      done
      shopt -u nullglob
      if [ "''${#found[@]}" -eq 1 ]; then
        printf -v "$var" '%s' "''${found[0]}"
        return 0
      fi
      if [ "''${#found[@]}" -gt 1 ]; then
        echo "rot-session: several ${compositorName} sessions are running; run this from inside the one to change" >&2
      fi
      return 1
    }
  '';

  compositors = {
    sway =
      let
        sway = config.programs.sway.package;
        swaymsg = "${sway}/bin/swaymsg";
      in
      {
        name = "Sway";
        session = "${sway}/bin/sway";
        functions = "";
        connect = ''
          if [ -z "''${SWAYSOCK:-}" ] || [ ! -S "$SWAYSOCK" ]; then
            SWAYSOCK=
            uid=$(id -u)
            pick_socket SWAYSOCK "$runtime_dir"/sway-ipc."$uid".*.sock || return 1
            export SWAYSOCK
          fi
        '';
        logout = "${swaymsg} exit";
        reload = "${swaymsg} reload";
        dpmsOff = "${swaymsg} 'output * power off'";
        dpmsOn = "${swaymsg} 'output * power on'";
        focusedOutput = "${swaymsg} -r -t get_outputs | ${jq} -r 'first(.[] | select(.focused) | .name) // empty'";
      };

    hyprland =
      let
        hyprland = config.programs.hyprland.package;
        hyprctl = "${hyprland}/bin/hyprctl";
      in
      {
        name = "Hyprland";
        session = "${hyprland}/bin/start-hyprland";
        # hyprctl prints "ok" or an error message and exits 0 either way for
        # dispatches, so the output is checked.
        functions = ''
          hypr_ok() {
            local out
            out=$("$@" 2>&1) || { echo "rot-session: $out" >&2; return 1; }
            case "$out" in
              ok | "ok"$'\n'*) return 0 ;;
              *)
                echo "rot-session: $out" >&2
                return 1
                ;;
            esac
          }
        '';
        connect = ''
          if [ -z "''${HYPRLAND_INSTANCE_SIGNATURE:-}" ] \
            || [ ! -S "$runtime_dir/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock" ]; then
            hypr_socket=
            pick_socket hypr_socket "$runtime_dir"/hypr/*/.socket.sock || return 1
            HYPRLAND_INSTANCE_SIGNATURE=$(basename "$(dirname "$hypr_socket")")
            export HYPRLAND_INSTANCE_SIGNATURE
          fi
        '';
        logout = "hypr_ok ${hyprctl} dispatch 'hl.dsp.exit()'";
        reload = "hypr_ok ${hyprctl} reload";
        dpmsOff = "hypr_ok ${hyprctl} dispatch 'hl.dsp.dpms({ action = \"off\" })'";
        dpmsOn = "hypr_ok ${hyprctl} dispatch 'hl.dsp.dpms({ action = \"on\" })'";
        focusedOutput = "${hyprctl} -j monitors | ${jq} -r 'first(.[] | select(.focused) | .name) // empty'";
      };

    niri =
      let
        niri = config.programs.niri.package;
        msg = "${niri}/bin/niri msg";
      in
      {
        name = "niri";
        session = "${niri}/bin/niri-session";
        functions = "";
        connect = ''
          if [ -z "''${NIRI_SOCKET:-}" ] || [ ! -S "$NIRI_SOCKET" ]; then
            NIRI_SOCKET=
            pick_socket NIRI_SOCKET "$runtime_dir"/niri.*.sock || return 1
            export NIRI_SOCKET
          fi
        '';
        logout = "${msg} action quit --skip-confirmation";
        reload = "${msg} action load-config-file";
        dpmsOff = "${msg} action power-off-monitors";
        dpmsOn = "${msg} action power-on-monitors";
        focusedOutput = "${msg} --json focused-output | ${jq} -r '.name // empty'";
      };
  };

  supported = compositors ? ${cfg.desktop};

  compositor =
    compositors.${cfg.desktop}
      or (throw "modules/desktops/common/wayland-lib.nix: rot.desktop = \"${cfg.desktop}\" is not a lean Wayland profile (expected one of ${lib.concatStringsSep ", " (builtins.attrNames compositors)})");

  compositorName = compositor.name;

  # rot-session: the one place that knows how to talk to the running
  # compositor. Used by the power menu, the idle service, screenshots and the
  # theme-apply program.
  sessionCtl = pkgs.writeShellApplication {
    name = "rot-session";
    runtimeInputs = [ pkgs.coreutils ];
    text = ''
      usage() {
        echo "usage: rot-session check|logout|reload|dpms-off|dpms-on|focused-output" >&2
        exit 2
      }

      ${pickSocket}

      ${compositor.functions}

      connect() {
        ${compositor.connect}
      }

      if [ "$#" -ne 1 ]; then
        usage
      fi
      case "$1" in
        check | logout | reload | dpms-off | dpms-on | focused-output) ;;
        *) usage ;;
      esac

      if ! connect; then
        echo "rot-session: no running ${compositorName} session found for user $(id -un)" >&2
        exit 1
      fi

      case "$1" in
        check) ;;
        logout) ${compositor.logout} ;;
        reload) ${compositor.reload} ;;
        dpms-off) ${compositor.dpmsOff} ;;
        dpms-on) ${compositor.dpmsOn} ;;
        focused-output) ${compositor.focusedOutput} ;;
      esac
    '';
  };

  lock = pkgs.writeShellApplication {
    name = "rot-lock";
    runtimeInputs = [ pkgs.swaylock ];
    text = ''
      ${themeFileFunction}

      # The user's own configuration wins, in swaylock's lookup order.
      config_home=''${XDG_CONFIG_HOME:-$HOME/.config}
      if [ -e "$HOME/.swaylock/config" ] || [ -e "$config_home/swaylock/config" ]; then
        exec swaylock --daemonize "$@"
      fi

      # -F/-e/-l: show failed attempts, ignore empty passwords, show Caps Lock.
      if theme=$(rot_theme_file swaylock.conf); then
        exec swaylock --daemonize --config "$theme" \
          --show-failed-attempts --ignore-empty-password --indicator-caps-lock "$@"
      fi
      exec swaylock --daemonize \
        --show-failed-attempts --ignore-empty-password --indicator-caps-lock "$@"
    '';
  };

  mako = pkgs.writeShellApplication {
    name = "rot-mako";
    runtimeInputs = [ pkgs.mako ];
    text = ''
      ${themeFileFunction}

      # mako reads only ~/.mako/config or $XDG_CONFIG_HOME/mako/config; a user
      # file there replaces the Rot theme entirely.
      config_home=''${XDG_CONFIG_HOME:-$HOME/.config}
      if [ -e "$HOME/.mako/config" ] || [ -e "$config_home/mako/config" ]; then
        exec mako "$@"
      fi
      if theme=$(rot_theme_file mako.conf); then
        exec mako --config "$theme" "$@"
      fi
      exec mako "$@"
    '';
  };

  powerMenu = s.mkPowerMenu {
    menu = "fuzzel --dmenu --prompt 'Power: ' --lines 5 --width 24";
    runtimeInputs = [ pkgs.fuzzel ];
    lock = "${lock}/bin/rot-lock";
    logout = "${sessionCtl}/bin/rot-session logout";
  };

  screenshot = pkgs.writeShellApplication {
    name = "rot-screenshot";
    runtimeInputs = s.screenshotInputs ++ [
      pkgs.grim
      pkgs.slurp
      pkgs.wl-clipboard
      pkgs.libnotify
    ];
    text = ''
      usage() {
        echo "usage: rot-screenshot screen|region" >&2
        exit 2
      }

      ${s.screenshotFunction}

      [ "$#" -eq 1 ] || usage
      case "$1" in
        screen | region) ;;
        *) usage ;;
      esac

      if [ "$1" = region ]; then
        # Cancelling the selection (Escape) is not an error.
        geometry=$(slurp -d) || exit 0
      fi
      file=$(rot_screenshot_file)

      if [ "$1" = region ]; then
        grim -g "$geometry" "$file"
      else
        output=$(${sessionCtl}/bin/rot-session focused-output || true)
        if [ -n "$output" ]; then
          grim -o "$output" "$file"
        else
          grim "$file"
        fi
      fi

      wl-copy --type image/png <"$file" || echo "rot-screenshot: could not copy to the clipboard" >&2
      notify-send --app-name=Screenshot --icon="$file" \
        "Screenshot saved" "$file (also copied to the clipboard)" || true
    '';
  };

  themeFiles = {
    templates = {
      "foot.ini" = ../../../themes/foot/foot.ini.in;
      "fuzzel.ini" = ../../../themes/fuzzel/fuzzel.ini.in;
      "mako.conf" = ../../../themes/mako/mako.conf.in;
      "swaylock.conf" = ../../../themes/swaylock/swaylock.conf.in;
    };
    native = {
      "foot.ini" = ../../../themes/foot/native.ini;
      "fuzzel.ini" = ../../../themes/fuzzel/native.ini;
      "mako.conf" = ../../../themes/mako/native.conf;
      "swaylock.conf" = ../../../themes/swaylock/native.conf;
    };
  };

  mkThemeTree =
    {
      name,
      templates,
      native,
    }:
    let
      overlap = builtins.filter (f: themeFiles.templates ? ${f} || themeFiles.native ? ${f}) (
        builtins.attrNames templates ++ builtins.attrNames native
      );
    in
    assert
      overlap == [ ]
      || throw "wayland-lib.nix mkThemeTree ${name}: files already provided by the shared Wayland session: ${lib.concatStringsSep ", " overlap}";
    themeLib.mkThemeTree look {
      inherit name;
      templates = themeFiles.templates // templates;
      native = themeFiles.native // native;
    };

  # /etc/rot/theme-apply <mode> for a lean Wayland profile.
  #
  #   1. validates the mode and the theme tree,
  #   2. checks that this user's compositor is running,
  #   3. atomically retargets ~/.local/state/rot/theme,
  #   4. applies GTK/icon/cursor/colour-scheme settings (rot-gsettings-apply),
  #   5. reloads the compositor and the session helpers.
  # Every step runs; the exit status is non-zero if any of them failed.
  mkThemeApply =
    {
      # Extra shell commands run after the compositor reload; they may call
      # `fail "message"` to record an error.
      reloadHelpers ? "",
    }:
    pkgs.writeShellApplication {
      name = "rot-theme-apply";
      runtimeInputs = [
        pkgs.coreutils
        pkgs.procps
        pkgs.mako
      ];
      text = ''
        usage() {
          echo "usage: /etc/rot/theme-apply dark|light" >&2
          exit 2
        }

        [ "$#" -eq 1 ] || usage
        mode=$1
        case "$mode" in
          dark) foot_signal=USR1 ;;
          light) foot_signal=USR2 ;;
          *) usage ;;
        esac
        ${s.modeCheck}

        target=/etc/rot/theme/$mode
        if [ ! -d "$target" ]; then
          echo "rot-theme-apply: $target does not exist; the ${compositorName} theme tree is not installed" >&2
          exit 1
        fi

        if ! ${sessionCtl}/bin/rot-session check; then
          echo "rot-theme-apply: start a ${compositorName} session and run this from inside it" >&2
          exit 1
        fi

        status=0
        fail() {
          echo "rot-theme-apply: $*" >&2
          status=1
        }

        ${s.retargetFunction}
        if ! rot_retarget "$HOME/.local/state/rot/theme" "$target"; then
          echo "rot-theme-apply: move ~/.local/state/rot/theme away and try again" >&2
          exit 1
        fi

        ${themeLib.gsettingsApply look}/bin/rot-gsettings-apply "$mode" \
          || fail "GTK settings were not applied"

        ${sessionCtl}/bin/rot-session reload || fail "${compositorName} did not reload its configuration"

        # Running terminals switch their colour section; new ones read the link.
        pkill -"$foot_signal" -x -u "$(id -u)" foot || true

        # mako runs only while notifications are shown or queued (D-Bus
        # activated); reloading re-reads the linked theme file.
        if pgrep -x -u "$(id -u)" mako >/dev/null; then
          makoctl reload || fail "mako did not reload its configuration"
        fi

        ${reloadHelpers}

        exit "$status"
      '';
    };

  # Waybar for Hyprland and niri: a generated configuration with text
  # labels on every module, the style from the active theme mode, and a user
  # unit bound to the graphical session. A user's ~/.config/waybar/config
  # (or config.jsonc) replaces both, in Waybar's own lookup.
  mkWaybar =
    {
      # Waybar module names of the compositor, e.g. "niri/workspaces".
      workspaces,
      window,
    }:
    let
      ppd = config.services.power-profiles-daemon;
      foot = "${config.programs.foot.package}/bin/foot";
      wpctl = "${config.services.pipewire.wireplumber.package}/bin/wpctl";
      brightnessctl = "${pkgs.brightnessctl}/bin/brightnessctl";

      settings = {
        layer = "top";
        position = "top";
        spacing = 0;
        modules-left = [ workspaces ];
        modules-center = [ window ];
        modules-right = [
          "network"
          "wireplumber"
        ]
        ++ lib.optional ppd.enable "power-profiles-daemon"
        ++ lib.optionals cfg.hardware.laptop [
          "backlight"
          "battery"
        ]
        ++ [
          "clock"
          "tray"
          "custom/power"
        ];

        ${window} = {
          max-length = 80;
        };
        network = {
          interval = 10;
          format-wifi = "WLAN {essid} {signalStrength}%";
          format-ethernet = "ETH {ifname}";
          format-linked = "ETH {ifname} no address";
          format-disconnected = "NET down";
          format-disabled = "NET off";
          tooltip-format = "{ifname}: {ipaddr}/{cidr} via {gwaddr}";
          on-click = "${pkgs.networkmanagerapplet}/bin/nm-connection-editor";
          on-click-right = "${foot} ${pkgs.networkmanager}/bin/nmtui";
        };
        wireplumber = {
          format = "VOL {volume}%";
          format-muted = "VOL muted";
          max-volume = 100;
          scroll-step = 5;
          on-click = "${pkgs.pavucontrol}/bin/pavucontrol";
          on-click-right = "${wpctl} set-mute @DEFAULT_AUDIO_SINK@ toggle";
        };
        clock = {
          interval = 10;
          format = "{:%a %d %b %H:%M}";
          tooltip-format = "<tt>{calendar}</tt>";
        };
        tray = {
          spacing = 6;
        };
        "custom/power" = {
          format = "POWER";
          tooltip = false;
          on-click = "${powerMenu}/bin/rot-power-menu";
        };
      }
      // lib.optionalAttrs ppd.enable {
        # A click cycles the profiles (Waybar's own behaviour).
        power-profiles-daemon = {
          format = "PROFILE {profile}";
          tooltip-format = "Power profile: {profile}\nDriver: {driver}";
        };
      }
      // lib.optionalAttrs cfg.hardware.laptop {
        backlight = {
          format = "BRIGHT {percent}%";
          on-scroll-up = "${brightnessctl} set 5%+";
          on-scroll-down = "${brightnessctl} set 5%-";
        };
        battery = {
          interval = 30;
          states = {
            warning = 30;
            critical = 15;
          };
          format = "BAT {capacity}%";
          format-charging = "CHG {capacity}%";
          format-plugged = "AC {capacity}%";
          format-full = "BAT full";
        };
      };

      configFile = pkgs.writeText "rot-waybar.json" (builtins.toJSON settings);

      wrapper = pkgs.writeShellApplication {
        name = "rot-waybar";
        runtimeInputs = [ pkgs.waybar ];
        text = ''
          ${themeFileFunction}

          config_home=''${XDG_CONFIG_HOME:-$HOME/.config}
          if [ -e "$config_home/waybar/config" ] || [ -e "$config_home/waybar/config.jsonc" ]; then
            exec waybar "$@"
          fi
          if style=$(rot_theme_file waybar.css); then
            exec waybar --config ${configFile} --style "$style" "$@"
          fi
          exec waybar --config ${configFile} "$@"
        '';
      };
    in
    {
      inherit configFile wrapper;
      # systemd.user.services.rot-waybar
      unit = s.sessionUnit // {
        description = "Waybar status bar";
        documentation = [ "man:waybar(5)" ];
        serviceConfig = {
          ExecStart = "${wrapper}/bin/rot-waybar";
          # SIGUSR2 makes Waybar re-read its configuration and style.
          ExecReload = "${pkgs.coreutils}/bin/kill -USR2 $MAINPID";
          Restart = "on-failure";
          RestartSec = 2;
        };
      };
      # For mkThemeApply's reloadHelpers.
      reload = ''
        if ${systemctl} --user --quiet is-active rot-waybar.service; then
          ${systemctl} --user reload rot-waybar.service || fail "Waybar did not reload its style"
        fi
      '';
    };

  # Output scale as the compositors' configs read it best: 2.0 -> "2",
  # 1.25 -> "1.25". toString on a float would give "2.000000".
  scaleString =
    s:
    if builtins.isInt s then
      toString s
    else
      let
        str = toString s;
        m = builtins.match "([0-9]+)\\.([0-9]*[1-9])?0*" str;
      in
      if m == null then
        str
      else if builtins.elemAt m 1 == null then
        builtins.elemAt m 0
      else
        "${builtins.elemAt m 0}.${builtins.elemAt m 1}";

in
{
  inherit
    supported
    compositor
    sessionCtl
    lock
    mako
    powerMenu
    screenshot
    themeFiles
    mkThemeTree
    mkThemeApply
    mkWaybar
    scaleString
    ;
  inherit (s)
    groupApps
    launch
    systemModeTheme
    userThemeLink
    ;
}
