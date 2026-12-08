# Application group `flatpak`: Flatpak with the Flathub remote for the
# system installation.
#
#   - services.flatpak: the flatpak CLI, system helper (D-Bus activated),
#     /var/lib/flatpak/exports and ~/.local/share/flatpak/exports in
#     XDG_DATA_DIRS. Portals are required by Flatpak (asserted upstream) and
#     are configured by every graphical Rot profile.
#   - Native software centres follow upstream: Plasma installs Discover and
#     its Flatpak KCM, GNOME installs GNOME Software when Flatpak is enabled.
#   - Flathub is added once by `rot-flathub-remote.service`:
#       * it runs only while /var/lib/rot/flatpak/flathub-remote-added is
#         absent, so
#         after the first success it never runs again, and a remote the
#         administrator later removes stays removed;
#       * it wants and is ordered after network-online.target, a legitimate
#         consumer (it downloads https://dl.flathub.org/repo/flathub.flatpakrepo);
#       * DefaultDependencies=no keeps multi-user.target from being ordered
#         after it, so boot and login never wait for the network or for
#         Flathub; it is ordered after sysinit.target and the state
#         directory's mount explicitly instead;
#       * offline at boot, it fails and retries every five minutes for about
#         an hour (start limit 12 per hour); the next boot tries again.
#
# Flatpak applications keep their own update and data lifecycle
# (`flatpak update`, ~/.var/app); Nix generations and rollbacks do not cover
# them. On ARM64 only applications published for aarch64 are available.
{
  config,
  lib,
  ...
}:
let
  enabled = config.rot.groups.flatpak.enable;
  flatpak = config.services.flatpak.package;
  flag = "/var/lib/rot/flatpak/flathub-remote-added";
in
{
  config = lib.mkIf enabled {
    services.flatpak.enable = true;

    systemd.services.rot-flathub-remote = {
      description = "Add the Flathub remote to the system Flatpak installation";
      wantedBy = [ "multi-user.target" ];
      wants = [ "network-online.target" ];
      after = [
        "sysinit.target"
        "network-online.target"
        "nss-lookup.target"
      ];
      conflicts = [ "shutdown.target" ];
      before = [ "shutdown.target" ];

      unitConfig = {
        DefaultDependencies = false;
        ConditionPathExists = "!${flag}";
        RequiresMountsFor = [
          "/var/lib/flatpak"
          "/var/lib/rot/flatpak"
        ];
        StartLimitIntervalSec = "1h";
        StartLimitBurst = 12;
      };

      serviceConfig = {
        Type = "oneshot";
        # A subdirectory, so the mode of /var/lib/rot itself (management
        # state) is never touched by this unit.
        StateDirectory = "rot/flatpak";
        Restart = "on-failure";
        RestartSec = "5min";
        TimeoutStartSec = "3min";
      };

      script = ''
        ${lib.getExe' flatpak "flatpak"} remote-add --system --if-not-exists \
          flathub https://dl.flathub.org/repo/flathub.flatpakrepo
        touch ${flag}
      '';
    };
  };
}
