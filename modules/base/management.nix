# The `rot` management command and the local state it reads.
#
#   /etc/rot/release.json     release, host and effective Rot settings
#                             (desktop, appearance, enabled groups,
#                             hardware choices; format: docs/architecture.md,
#                             read by pkgs/rot/src/common/release.rs), so
#                             `rot get` and `rot group list` show the
#                             running state without evaluating Nix
#   /etc/rot/catalog.json     the catalog projection (rot.lib.catalogJson):
#                             desktops, groups, themes and machines that
#                             `rot set`, `rot group` and `rot list` validate
#                             against
#   /etc/rot/theme-apply      the desktop's appearance program (rot theme)
#   /run/lock/rot.lock        flock target serialising Rot mutations
#   /var/lib/rot/lock-backups lockfile backups written by `rot update`
#   <generation>/rot/release.json, <generation>/rot/host-source
#                             the metadata and exact host flake source
#                             (with flake.lock) each generation was built
#                             from, kept alive by the generation itself
#
# Nothing here runs at boot or login: the files are static, tmpfiles only
# creates an empty lock file and a directory, and `rot` runs on demand.
#
# Shell completions: the `rot` package ships share/bash-completion,
# share/zsh/site-functions and share/fish/vendor_completions.d. They are
# linked into the system path by the shells' own modules
# (programs.bash.completion.enable, on by default, programs.zsh.enable and
# programs.fish.enable add the matching environment.pathsToLink entries),
# so completions appear for every shell that is actually enabled.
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
      groups = lib.sort lib.lessThan (
        builtins.attrNames (lib.filterAttrs (_: g: g.enable) cfg.groups)
      );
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
    }

    (lib.mkIf (!cfg.installer.enable) {
      # Installer images install their own copy of the catalog
      # (images/installer-common.nix).
      environment.etc = {
        "rot/release.json".source = releaseJson;
        "rot/catalog.json".source = pkgs.writeText "rot-catalog.json" cfg.catalogJson;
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
