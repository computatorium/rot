# Application group `flatpak`: Flatpak with Flathub, added once by
# rot-flathub-remote.service (a remote you remove stays removed; boot never
# waits for it). Flatpak applications update with `flatpak update`, outside
# Nix generations.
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
    services.flatpak.enable = lib.mkDefault true;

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
