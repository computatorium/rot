# Capabilities every lean profile (Wayland and X11) needs and the window
# manager does not provide. common/lean-x11.nix and common/lean-wayland.nix
# rely on exactly this list:
#
#   secrets        GNOME Keyring as the Secret Service (org.freedesktop.secrets,
#                  D-Bus activated), unlocked at login through PAM.
#   polkit agent   polkit-gnome as the user unit rot-polkit-agent, bound to
#                  graphical-session.target.
#   network        nm-applet as a user unit (programs.nm-applet); on Wayland
#                  as a StatusNotifier item for the bar's tray.
#   audio          pavucontrol.
#   keys           brightnessctl and playerctl for the brightness and media
#                  keys the profiles bind.
#   text editor    Mousepad, the text/plain default (mkDefault, so a group
#                  or the user can choose another).
#   Bluetooth      blueman (manager and tray applet unit), only when
#                  hardware.bluetooth.enable.
#
# Deliberately not here: GVfs (the files group owns it), xdg-user-dirs (no
# login-time directory creation), seahorse (keys are managed through the
# applications that use them; Seahorse is a heavyweight addition).
#
# PAM: greetd and LightDM both use useDefaultRules = false and delegate to the
# `login` stack, so `security.pam.services.<dm>.enableGnomeKeyring` would have
# no effect. The keyring is unlocked by `login`'s own pam_gnome_keyring,
# which services.gnome.gnome-keyring enables; an assertion keeps it that way.
#
# Autostart: the helpers above run as systemd user units. Their packages
# also ship XDG autostart entries, which niri (xdg-desktop-autostart.target)
# and X11 sessions without a desktop manager would start a second time. The
# entries are hidden with standard `Hidden=true` overrides in /etc/xdg,
# which precedes the profile directories in XDG_CONFIG_DIRS; users' own
# ~/.config/autostart entries keep working. polkit-gnome's entry is never
# linked (its package is not installed system-wide) and GNOME Keyring's
# entries are OnlyShowIn GNOME-family desktops.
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
  enabled = d.preset == "lean" && !cfg.installer.enable;

  session = import ./session-lib.nix { inherit config lib pkgs; };
  inherit (session) sessionUnit;

  # Session helpers may start before the compositor has imported its display
  # variables into the user manager; they exit and are retried.
  retry = {
    Restart = "on-failure";
    RestartSec = 2;
  };

  hiddenAutostart = name: ''
    [Desktop Entry]
    Type=Application
    Name=${name}
    Comment=Started by the Rot session as a systemd user unit
    Hidden=true
  '';
in
{
  config = lib.mkIf enabled (
    lib.mkMerge [
      {
        assertions = [
          {
            assertion = config.security.pam.services.login.enableGnomeKeyring;
            message = ''
              The ${d.name} profile unlocks GNOME Keyring through the `login` PAM
              stack (greetd and LightDM delegate to it), but
              security.pam.services.login.enableGnomeKeyring is false. Re-enable it
              or turn off services.gnome.gnome-keyring deliberately together with
              this profile's Secret Service.
            '';
          }
        ]
        # The browser and file-manager shortcuts launch the groups' defaults.
        ++ session.groupAssertions;

        # Secret Service and its PAM unlock.
        services.gnome.gnome-keyring.enable = true;

        # Polkit authentication agent.
        systemd.user.services.rot-polkit-agent = sessionUnit // {
          description = "Polkit authentication agent (polkit-gnome)";
          serviceConfig = retry // {
            ExecStart = "${pkgs.polkit_gnome}/libexec/polkit-gnome-authentication-agent-1";
            TimeoutStopSec = 10;
          };
        };

        # Network controls.
        programs.nm-applet = {
          enable = true;
          indicator = d.display == "wayland";
        };
        systemd.user.services.nm-applet.serviceConfig = retry;
        environment.etc."xdg/autostart/nm-applet.desktop".text = hiddenAutostart "NetworkManager Applet";

        environment.systemPackages = [
          pkgs.pavucontrol
          pkgs.brightnessctl
          pkgs.playerctl
          pkgs.mousepad
        ];

        xdg.mime.defaultApplications."text/plain" = lib.mkDefault "org.xfce.mousepad.desktop";
      }

      (lib.mkIf config.hardware.bluetooth.enable {
        services.blueman.enable = true;
        # blueman ships blueman-applet.service (Type=dbus); start it with the
        # graphical session instead of through its autostart entry.
        systemd.user.services.blueman-applet = sessionUnit // {
          serviceConfig = retry;
        };
        environment.etc."xdg/autostart/blueman.desktop".text = hiddenAutostart "Blueman Applet";
      })
    ]
  );
}
