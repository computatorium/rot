# The `rot` command and the static state it reads: /etc/rot/release.json
# (release, host and effective settings; docs/architecture.md),
# /etc/rot/catalog.json, the lock file /run/lock/rot.lock, lockfile backups
# in /var/lib/rot/lock-backups, and each generation's rot/release.json and
# rot/host-source. Nothing here runs at boot or login.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;

  inputInfo = i: {
    rev = i.rev or null;
    narHash = i.narHash or null;
    lastModified = i.lastModified or null;
  };

  releaseJson = pkgs.writeText "rot-release.json" (
    builtins.toJSON {
      name = "Rot";
      inherit (cfg.release) version flakeUrl rev;
      nixpkgs = inputInfo (cfg.release.nixpkgs or { });
      appleSilicon = inputInfo (cfg.release.appleSilicon or { });
      inherit (cfg) platform desktop;
      inherit (cfg.appearance) theme mode;
      inherit (cfg.boot) splash;
      inherit (cfg.hardware) machine nvidia laptop;
      groups = lib.sort lib.lessThan (builtins.attrNames (lib.filterAttrs (_: g: g.enable) cfg.groups));
      inherit (config.system) stateVersion;
      host = {
        inherit (cfg.host) name flake input;
      };
    }
  );
in
{
  config = lib.mkMerge [
    {
      environment.systemPackages = [ cfg.packages.rot ];
      environment.etc."rot/catalog.json".source = pkgs.writeText "rot-catalog.json" cfg.catalogJson;
    }

    (lib.mkIf (!cfg.installer.enable) {
      environment.etc = {
        "rot/release.json".source = releaseJson;
      }
      // lib.optionalAttrs (cfg.session.themeApply != null) {
        "rot/theme-apply".source = lib.getExe cfg.session.themeApply;
      };

      # Each generation carries its own metadata and, when the host flake
      # passed `hostSource = self` to rot.lib.mkSystem, a reference to the
      # exact evaluated host source. Being a store reference of the system
      # closure, the source lives exactly as long as the generation.
      system.systemBuilderCommands = ''
        mkdir -p "$out/rot"
        ln -s ${releaseJson} "$out/rot/release.json"
      ''
      + lib.optionalString (cfg.host.source != null) ''
        ln -s ${lib.escapeShellArg "${cfg.host.source}"} "$out/rot/host-source"
      '';

      systemd.tmpfiles.rules = [
        "f /run/lock/rot.lock 0644 root root - -"
        "d /var/lib/rot 0755 root root - -"
        "d /var/lib/rot/lock-backups 0700 root root - -"
      ];
    })
  ];
}
