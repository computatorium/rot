# Pieces shared by every lean session (Wayland and X11), so that the power
# menu, screenshots, power profiles, the status blocks, group shortcuts and
# the theme-link handling behave the same on Sway, Hyprland, niri, i3,
# awesome, bspwm and Openbox. Not a NixOS module:
#
#   s = import ./common/session-lib.nix { inherit config lib pkgs; };
#
#   s.sessionUnit          wantedBy/partOf/after graphical-session.target
#   s.groupApps            { browser; files; }: desktop IDs (without
#                          .desktop) of the enabled web/files groups' MIME
#                          defaults, null when the group is off
#   s.launch id            shell command that starts a desktop entry
#   s.groupAssertions      assertions that enabled groups name a default
#   s.systemModeTheme      "/etc/rot/theme/<system mode>"
#   s.userThemeLink        "$HOME/.local/state/rot/theme" (shell syntax)
#   s.themeFileFunction    shell: rot_theme_file FILE [MODE]
#   s.retargetFunction     shell: rot_retarget LINK TARGET [force]
#   s.modeCheck            shell: exits 1 unless $mode is a mode of the palette
#   s.screenshotFunction   shell: rot_screenshot_file (needs screenshotInputs)
#   s.screenshotInputs     runtime inputs of screenshotFunction
#   s.powerProfile         rot-power-profile get|next
#   s.mkPowerMenu          rot-power-menu (script and desktop entry)
#   s.statusBlocks         i3status-rust block list (Sway and i3)
#   s.mkI3status           i3status-rust wrapper with the active theme
{
  config,
  lib,
  pkgs,
}:
let
  inherit (lib) escapeShellArg;

  cfg = config.rot;
  systemctl = "${config.systemd.package}/bin/systemctl";
  ppd = config.services.power-profiles-daemon;

  systemModeTheme = "/etc/rot/theme/${cfg.appearance.mode}";
  userThemeLink = "$HOME/.local/state/rot/theme";

  sessionUnit = {
    wantedBy = [ "graphical-session.target" ];
    partOf = [ "graphical-session.target" ];
    after = [ "graphical-session.target" ];
  };

  # Groups own the MIME defaults; sessions only read them to bind a shortcut
  # to the same application.
  desktopIdFor =
    mime:
    let
      v = config.xdg.mime.defaultApplications.${mime} or "";
      first = lib.head (lib.splitString ";" v);
    in
    if first == "" then null else lib.removeSuffix ".desktop" first;

  groupMimes = {
    browser = {
      group = "web";
      mime = "x-scheme-handler/http";
    };
    files = {
      group = "files";
      mime = "inode/directory";
    };
  };

  groupApps = lib.mapAttrs (
    _: g: if cfg.groups.${g.group}.enable then desktopIdFor g.mime else null
  ) groupMimes;

  groupAssertions = lib.mapAttrsToList (role: g: {
    assertion = cfg.groups.${g.group}.enable -> desktopIdFor g.mime != null;
    message = "rot.groups.${g.group} is enabled but sets no xdg.mime.defaultApplications.\"${g.mime}\"; the ${role} shortcut of the ${cfg.desktop} session needs it.";
  }) groupMimes;

  launch = id: "${pkgs.gtk3}/bin/gtk-launch ${escapeShellArg id}";

  # Theme file of the active mode: the user's link, else the system tree for
  # MODE (default: the system mode). Fails when neither is readable.
  themeFileFunction = ''
    rot_theme_file() {
      local f="${userThemeLink}/$1" mode="''${2:-${cfg.appearance.mode}}"
      case "$mode" in
        dark | light) ;;
        *) mode=${cfg.appearance.mode} ;;
      esac
      if [ -r "$f" ]; then
        printf '%s\n' "$f"
      elif [ -r "/etc/rot/theme/$mode/$1" ]; then
        printf '%s\n' "/etc/rot/theme/$mode/$1"
      else
        return 1
      fi
    }
  '';

  # The palette's modes: a one-variant palette cannot switch.
  look = (import ../../../themes/lib.nix { inherit lib pkgs; }).look cfg.appearance;
  modeCheck = ''
    case "$mode" in
      ${lib.concatStringsSep " | " look.modes}) ;;
      *)
        echo "rot: the ${cfg.appearance.palette} palette has no $mode variant; \`rot theme set\` chooses a palette with both" >&2
        exit 1
        ;;
    esac
  '';

  # Atomically point LINK at TARGET (rename over the old link). With "force"
  # the link is replaced even when it already points there, which produces
  # the directory event that file watchers (Alacritty) reload on. A non-link
  # at LINK is a user override: left alone, status 1.
  retargetFunction = ''
    rot_retarget() {
      local link="$1" target="$2" tmp
      if [ "''${3:-}" != force ] && [ "$(readlink "$link" 2>/dev/null || true)" = "$target" ]; then
        return 0
      fi
      if [ -e "$link" ] && [ ! -L "$link" ]; then
        echo "rot: $link exists and is not a symbolic link; left unchanged" >&2
        return 1
      fi
      mkdir -p "$(dirname "$link")"
      tmp="$(dirname "$link")/.$(basename "$link").$$"
      ln -sfn "$target" "$tmp"
      mv -T -f "$tmp" "$link"
    }
  '';

  # XDG_PICTURES_DIR/Screenshots/Screenshot from <date> <time>.png (niri's
  # built-in screenshots use the same name).
  screenshotFunction = ''
    rot_screenshot_file() {
      local dir
      dir=$(xdg-user-dir PICTURES 2>/dev/null || true)
      if [ -z "$dir" ] || [ "$dir" = "$HOME" ]; then
        dir=$HOME/Pictures
      fi
      mkdir -p "$dir/Screenshots"
      printf '%s\n' "$dir/Screenshots/$(date '+Screenshot from %Y-%m-%d %H-%M-%S.png')"
    }
  '';
  screenshotInputs = [
    pkgs.coreutils
    pkgs.xdg-user-dirs
  ];

  powerProfile = pkgs.writeShellApplication {
    name = "rot-power-profile";
    runtimeInputs = [ ppd.package ];
    text = ''
      # rot-power-profile get|next: show the active profile, or cycle
      # power-saver -> balanced -> performance (when the platform has it).
      case "''${1:-get}" in
        get) powerprofilesctl get 2>/dev/null || echo "n/a" ;;
        next)
          current=$(powerprofilesctl get 2>/dev/null) || exit 0
          case "$current" in
            power-saver) order=(balanced performance power-saver) ;;
            balanced) order=(performance power-saver balanced) ;;
            *) order=(power-saver balanced performance) ;;
          esac
          for profile in "''${order[@]}"; do
            if powerprofilesctl set "$profile" 2>/dev/null; then
              exit 0
            fi
          done
          exit 1
          ;;
        *)
          echo "usage: rot-power-profile get|next" >&2
          exit 2
          ;;
      esac
    '';
  };

  # The power menu of every lean session: the same five entries, shown by the
  # session's own dmenu-style menu, also listed in the application launcher.
  mkPowerMenu =
    {
      # Shell command reading entries on stdin and printing the choice.
      menu,
      runtimeInputs ? [ ],
      # Shell commands (simple commands; a leading VAR=value is allowed).
      lock,
      logout,
    }:
    let
      script = pkgs.writeShellApplication {
        name = "rot-power-menu";
        inherit runtimeInputs;
        text = ''
          choice=$(printf '%s\n' "Lock" "Log out" "Suspend" "Reboot" "Power off" | ${menu}) || exit 0
          case "$choice" in
            "Lock") ${lock} ;;
            "Log out") ${logout} ;;
            "Suspend") exec ${systemctl} suspend ;;
            "Reboot") exec ${systemctl} reboot ;;
            "Power off") exec ${systemctl} poweroff ;;
            "") exit 0 ;;
            *)
              echo "rot-power-menu: unknown choice: $choice" >&2
              exit 1
              ;;
          esac
        '';
      };
      desktopItem = pkgs.makeDesktopItem {
        name = "rot-power-menu";
        desktopName = "Power Menu";
        genericName = "Lock, log out, suspend, reboot or power off";
        comment = "Lock the screen, end the session, suspend, reboot or power off";
        exec = "${script}/bin/rot-power-menu";
        icon = "system-shutdown";
        categories = [
          "System"
          "Settings"
        ];
        keywords = [
          "lock"
          "logout"
          "log out"
          "suspend"
          "sleep"
          "reboot"
          "restart"
          "shutdown"
          "power off"
        ];
      };
    in
    pkgs.symlinkJoin {
      name = "rot-power-menu";
      paths = [
        script
        desktopItem
      ];
      meta.mainProgram = "rot-power-menu";
    };

  # i3status-rust blocks of the Sway and i3 bars: text labels (icons =
  # "none"), clickable network, audio, power-profile and power entries.
  statusBlocks =
    {
      network,
      networkAlt ? null,
      audio,
      power,
    }:
    let
      click = button: cmd: { inherit button cmd; };
    in
    [
      {
        block = "net";
        format = " $icon {$ssid $signal_strength|$ip} ";
        inactive_format = " $icon down ";
        missing_format = " NET none ";
        interval = 5;
        click = [ (click "left" network) ] ++ lib.optional (networkAlt != null) (click "right" networkAlt);
      }
      {
        # Right click mutes, the wheel changes the volume (block defaults).
        block = "sound";
        driver = "auto";
        step_width = 5;
        max_vol = 100;
        click = [ (click "left" audio) ];
      }
    ]
    ++ lib.optionals cfg.hardware.laptop [
      {
        block = "backlight";
        missing_format = "";
      }
      {
        block = "battery";
        driver = "upower";
        missing_format = "";
      }
    ]
    ++ lib.optionals ppd.enable [
      {
        block = "custom";
        shell = pkgs.runtimeShell;
        command = "${powerProfile}/bin/rot-power-profile get";
        format = " PROFILE $text ";
        interval = 60;
        click = [
          {
            button = "left";
            cmd = "${powerProfile}/bin/rot-power-profile next";
            sync = true;
            update = true;
          }
        ];
      }
    ]
    ++ [
      {
        block = "time";
        format = " $timestamp.datetime(f:'%a %d %b %H:%M') ";
        interval = 10;
      }
      {
        block = "custom";
        shell = pkgs.runtimeShell;
        command = "true";
        format = " POWER ";
        interval = "once";
        click = [ (click "left" power) ];
      }
    ];

  # rot-i3status [MODE]: i3status-rust with the given blocks and the active
  # theme mode. ~/.config/i3status-rust/config.toml replaces both. The
  # argument is ignored; i3 passes the mode so that a reload after `rot
  # theme` restarts the status command.
  mkI3status =
    blocks:
    let
      blocksFile = (pkgs.formats.toml { }).generate "rot-i3status-rust-blocks.toml" {
        icons.icons = "none";
        block = blocks;
      };
    in
    pkgs.writeShellApplication {
      name = "rot-i3status";
      runtimeInputs = [
        pkgs.i3status-rust
        pkgs.coreutils
      ];
      text = ''
        ${themeFileFunction}

        config_home=''${XDG_CONFIG_HOME:-$HOME/.config}
        if [ -f "$config_home/i3status-rust/config.toml" ]; then
          exec i3status-rs "$config_home/i3status-rust/config.toml"
        fi

        if [ -z "''${XDG_RUNTIME_DIR:-}" ] || [ ! -d "$XDG_RUNTIME_DIR" ]; then
          echo "rot-i3status: XDG_RUNTIME_DIR is not set; using the plain block list" >&2
          exec i3status-rs ${blocksFile}
        fi

        dir=$XDG_RUNTIME_DIR/rot
        # XDG_RUNTIME_DIR is private to the user (0700).
        mkdir -p "$dir"
        out=$dir/i3status-rust.toml
        {
          # A TOML literal string: the path must not contain a single quote.
          if theme=$(rot_theme_file i3status-rust.toml); then
            case "$theme" in
              *"'"*) echo "rot-i3status: $theme contains a quote; using the default colours" >&2 ;;
              *) printf "[theme]\ntheme = '%s'\n\n" "$theme" ;;
            esac
          fi
          cat ${blocksFile}
        } >"$out.tmp.$$"
        mv -f "$out.tmp.$$" "$out"
        exec i3status-rs "$out"
      '';
    };
in
{
  inherit
    sessionUnit
    groupApps
    groupAssertions
    launch
    systemModeTheme
    userThemeLink
    themeFileFunction
    retargetFunction
    modeCheck
    screenshotFunction
    screenshotInputs
    powerProfile
    mkPowerMenu
    statusBlocks
    mkI3status
    ;
}
