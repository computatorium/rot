# Capabilities shared by the lean Wayland profiles (sway, hyprland, niri):
# login, terminal, launcher, notifications, locking, idle handling,
# screenshots, clipboard and display tools, and the power menu.
#
#   login          greetd with tuigreet on VT1 (the only login manager).
#                  The session list is the system's wayland-sessions
#                  directory, linked at a stable path so remembered choices
#                  survive rebuilds. Optional autologin follows
#                  services.displayManager.autoLogin.
#   terminal       foot (/etc/xdg/foot/foot.ini): both colour sections are
#                  generated from the palette; the active mode comes from
#                  ~/.local/state/rot/theme/foot.ini.
#   launcher       fuzzel: real desktop-entry discovery (applications,
#                  categories, icons, Terminal=true through foot).
#   notifications  mako, D-Bus activated on the first notification through
#                  its upstream user unit (no autostart).
#   lock / idle    swaylock through rot-lock; swayidle as a user unit bound
#                  to the graphical session: lock after 5 minutes, displays
#                  off after 10, lock before sleep and on logind's Lock.
#   screenshots    rot-screenshot (grim, slurp, wl-clipboard) into
#                  XDG_PICTURES_DIR/Screenshots and the clipboard.
#   displays       wdisplays (output layout and scale, interactive).
#   power          rot-power-menu: lock, log out, suspend, reboot, power off,
#                  from a key binding, the status bar and the launcher.
#   XWayland       enabled; niri reaches it through xwayland-satellite.
#
# Not installed: swappy (screenshots are saved and copied directly; any image
# viewer or editor opens them) and kanshi (wdisplays, the compositors' own
# output handling and their hot-plug defaults cover docking without a
# second always-running daemon).
#
# Nothing here runs at login except what the graphical session target pulls
# in; no Nix evaluation or network access happens in the session.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;
  catalog = import ../../../catalog.nix;
  d = catalog.desktops.${cfg.desktop};
  enabled = d.preset == "lean" && d.display == "wayland" && !cfg.installer.enable;

  wl = import ./wayland-lib.nix { inherit config lib pkgs; };
  session = import ./session-lib.nix { inherit config lib pkgs; };
  themeLib = import ../../../themes/lib.nix { inherit lib pkgs; };

  autoLogin = config.services.displayManager.autoLogin;
  systemctl = "${config.systemd.package}/bin/systemctl";
  foot = config.programs.foot.package;

  # Stable session directory for tuigreet: it remembers the chosen session by
  # path, and a store path would change with every rebuild.
  sessionsDir = "/etc/rot/greeter/wayland-sessions";

  # The greeter follows the system mode only (`rot.appearance.mode`); a
  # user's `rot theme` changes their session, not the login screen. Named
  # colours keep the Linux console's 16-colour approximation predictable.
  # `native` keeps tuigreet's own colours.
  greeterTheme =
    {
      dark = "text=white;time=gray;container=black;border=darkgray;title=white;greet=white;prompt=white;input=white;action=gray;button=white";
      light = "text=black;time=darkgray;container=white;border=gray;title=black;greet=black;prompt=black;input=black;action=darkgray;button=black";
    }
    .${cfg.appearance.mode};

  tuigreetCommand = lib.concatStringsSep " " (
    [
      "${pkgs.tuigreet}/bin/tuigreet"
      "--sessions"
      sessionsDir
      "--cmd"
      (lib.escapeShellArg wl.compositor.session)
      "--remember"
      "--remember-user-session"
      "--time"
      "--asterisks"
      "--power-shutdown"
      (lib.escapeShellArg "${systemctl} poweroff")
      "--power-reboot"
      (lib.escapeShellArg "${systemctl} reboot")
    ]
    ++ lib.optionals (cfg.appearance.theme != "native") [
      "--theme"
      (lib.escapeShellArg greeterTheme)
    ]
  );

  # foot: both colour sections from the palette of the configured theme.
  # Regular/bright black and white follow the background, so programs that
  # print "black" or "white" stay readable in both modes; the chromatic ANSI
  # colours are lighter on the dark background and darker on the light one.
  footColors =
    mode:
    let
      t = themeLib.tokens cfg.appearance.theme mode;
      ansi =
        {
          dark = {
            regular1 = "e06c6c";
            regular2 = "6cb86c";
            regular3 = "d0b060";
            regular4 = "7a9ee0";
            regular5 = "c08ad8";
            regular6 = "60b8b8";
            bright1 = "ff9090";
            bright2 = "90d890";
            bright3 = "f0d080";
            bright4 = "a0c0ff";
            bright5 = "e0b0ff";
            bright6 = "90e0e0";
          };
          light = {
            regular1 = "b01c1c";
            regular2 = "1c721c";
            regular3 = "7a5a00";
            regular4 = "1c4fb0";
            regular5 = "7a2a9a";
            regular6 = "0a6a6a";
            bright1 = "d03030";
            bright2 = "2a8a2a";
            bright3 = "906c00";
            bright4 = "2a62d0";
            bright5 = "9030b8";
            bright6 = "107e7e";
          };
        }
        .${mode};
    in
    {
      foreground = t.hexText;
      background = t.hexBackground;
      regular0 = t.hexSurface;
      regular7 = t.hexMuted;
      bright0 = t.hexUnfocused;
      bright7 = t.hexText;
      selection-foreground = t.hexSelectionText;
      selection-background = t.hexSelection;
    }
    // ansi;

  footSettings = {
    main = {
      # The active mode for new windows comes from the per-user link.
      include = [ "~/.local/state/rot/theme/foot.ini" ];
    }
    // lib.optionalAttrs (cfg.appearance.theme != "native") {
      font = "${themeLib.palette.${cfg.appearance.theme}.dark.monoFont}:size=${
        toString themeLib.palette.${cfg.appearance.theme}.dark.fontSize
      }";
    };
  }
  // lib.optionalAttrs (cfg.appearance.theme != "native") {
    colors-dark = footColors "dark";
    colors-light = footColors "light";
  };

  fuzzelIni = ''
    # Rot fuzzel configuration. Appearance comes from the active mode's theme
    # file; ~/.config/fuzzel/fuzzel.ini replaces this file entirely.
    [main]
    include=~/.local/state/rot/theme/fuzzel.ini
    terminal=${foot}/bin/foot -e
    layer=overlay
    lines=12
    width=40
    icons-enabled=yes
  '';

  idleCommand = lib.escapeShellArgs [
    "${pkgs.swayidle}/bin/swayidle"
    "-w"
    "timeout"
    "300"
    "${wl.lock}/bin/rot-lock"
    "timeout"
    "600"
    "${wl.sessionCtl}/bin/rot-session dpms-off"
    "resume"
    "${wl.sessionCtl}/bin/rot-session dpms-on"
    "before-sleep"
    "${wl.lock}/bin/rot-lock"
    "lock"
    "${wl.lock}/bin/rot-lock"
    "idlehint"
    "300"
  ];

in
{
  config = lib.mkIf enabled (
    lib.mkMerge [
      {
        assertions = [
          {
            assertion = wl.supported;
            message = "modules/desktops/common/lean-wayland.nix: the lean Wayland session has no compositor back end for rot.desktop = \"${cfg.desktop}\" (sway, hyprland and niri are supported).";
          }
        ];

        # Login: greetd + tuigreet on VT1.
        services.greetd = {
          enable = true;
          # Text greeter: greetd owns VT1 with TTY reset/hangup so boot
          # messages do not draw over tuigreet.
          useTextGreeter = true;
          # tuigreet does not talk to Plymouth: greetd waits for
          # plymouth-quit-wait.service, so the splash has handed the
          # console back before the greeter draws.
          greeterManagesPlymouth = false;
          settings = {
            default_session = {
              command = tuigreetCommand;
              user = "greeter";
            };
          }
          // lib.optionalAttrs (autoLogin.enable && autoLogin.user != null) {
            # Explicit autologin: the first session starts without the
            # greeter; logging out returns to tuigreet.
            initial_session = {
              inherit (autoLogin) user;
              command = wl.compositor.session;
            };
          };
        };

        environment.etc."rot/greeter/wayland-sessions".source =
          "${config.services.displayManager.sessionData.desktops}/share/wayland-sessions";

        # Terminal.
        programs.foot = {
          enable = true;
          settings = footSettings;
        };

        # Launcher.
        environment.etc."xdg/fuzzel/fuzzel.ini".text = fuzzelIni;

        # Locking: PAM service for swaylock (unlock with the login password).
        security.pam.services.swaylock = { };

        # Notifications: mako's own D-Bus service and user unit (Type=dbus,
        # PartOf graphical-session.target, only under Wayland), started on
        # the first notification. The drop-in points it at the Rot theme.
        services.dbus.packages = [ pkgs.mako ];
        systemd.packages = [ pkgs.mako ];
        systemd.user.services.mako.serviceConfig.ExecStart = [
          ""
          "${wl.mako}/bin/rot-mako"
        ];

        # Idle: lock, displays off, lock before sleep and on `loginctl lock-session`.
        systemd.user.services.rot-idle = session.sessionUnit // {
          description = "Idle management: screen lock and display power";
          documentation = [ "man:swayidle(1)" ];
          serviceConfig = {
            ExecStart = idleCommand;
            # The compositor imports WAYLAND_DISPLAY into the user manager
            # while the session target starts; retry until it is there.
            Restart = "on-failure";
            RestartSec = 2;
          };
        };

        programs.xwayland.enable = true;

        environment.systemPackages = [
          pkgs.fuzzel
          pkgs.mako
          pkgs.swaylock
          pkgs.swayidle
          pkgs.grim
          pkgs.slurp
          pkgs.wl-clipboard
          pkgs.wdisplays
          pkgs.libnotify
          wl.sessionCtl
          wl.lock
          wl.powerMenu
          wl.screenshot
        ];
      }
    ]
  );
}
