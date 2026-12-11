# What every lean profile needs and its window manager lacks: GNOME Keyring
# (unlocked at login by the `login` PAM stack), a polkit agent, nm-applet,
# pavucontrol, brightness and media key tools, Mousepad and, with Bluetooth,
# blueman. The helpers run as systemd user units; their XDG autostart
# entries are hidden so sessions do not start them twice.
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
        services.gnome.gnome-keyring.enable = lib.mkDefault true;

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
          enable = lib.mkDefault true;
          indicator = lib.mkDefault (d.display == "wayland");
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
        services.blueman.enable = lib.mkDefault true;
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
