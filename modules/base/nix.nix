# Package manager configuration.
#
# Package manager: stable Lix from the pinned Nixpkgs (Lix 2.95 at this
# revision, `lixPackageSets.stable = lix_2_95`). Checked at this pin:
#   - nixos/modules/programs/lix.nix runs the daemon whenever
#     `nix.package.pname == "lix"` (services/system/nix-daemon.nix steps
#     aside for Lix), so the daemon, sockets and tmpfiles come from Lix.
#   - nixos/modules/installer/tools/tools.nix builds
#     `system.build.nixos-rebuild` as `nixos-rebuild-ng.override { nix =
#     config.nix.package; }`, the same override Nixpkgs ships as
#     `lixPackageSets.stable.nixos-rebuild-ng`; nixos-install, nixos-enter and
#     nixos-option are shell scripts that call whatever `nix` is on PATH.
#   - the generated nix.conf is validated by the package's own `nix`;
#     Lix's passthru tests run the NixOS nix-misc test with
#     `nix.package = lix`, which exercises exactly this path.
# No blocker was found, so Lix is used; `nix.package` stays a plain
# mkDefault, overriding it with `pkgs.nix` is the only change needed to use
# upstream Nix instead.
#
# Pinned package set for ordinary tooling: Rot hosts are built with
# `nixpkgs.lib.nixosSystem` (lib.mkSystem), which sets
# `nixpkgs.flake.source` to the host's nixpkgs input (following the Rot
# release). nixos/modules/misc/nixpkgs-flake.nix then defaults
# `setFlakeRegistry` and `setNixPath` to true: the system registry maps
# `nixpkgs` to that store path and NIX_PATH is `nixpkgs=flake:nixpkgs`, so
# `nix shell nixpkgs#foo`, `nix run nixpkgs#foo` and `<nixpkgs>` all use
# the release's pinned Nixpkgs without fetching anything. Channels are
# disabled because nothing on a Rot system reads them and a stale root
# channel would shadow `<nixpkgs>` when NIX_PATH is unset (see
# nixos/modules/config/nix-channel.nix).
#
# Cleanup is explicit: no automatic garbage collection or store
# optimisation (`nix.gc.automatic` and `nix.optimise.automatic` stay at the
# upstream default `false`). Old generations are removed with
# `sudo nix-collect-garbage --delete-older-than <age>`; the boot menu keeps
# a bounded number of entries (modules/base/boot.nix).
#
# Trusted users stay at the upstream default (`root` only); administrators
# use sudo.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;
in
{
  config = {
    assertions = [
      {
        assertion = cfg.cache.substituters != [ ] -> cfg.cache.trustedPublicKeys != [ ];
        message = ''
          rot.cache.substituters is set (${lib.concatStringsSep ", " cfg.cache.substituters}) but
          rot.cache.trustedPublicKeys is empty. Nix only accepts signed paths, so a
          cache without its public key is never used. Add the cache's public key.
        '';
      }
    ];

    nix = {
      package = lib.mkDefault pkgs.lixPackageSets.stable.lix;

      # nixos/modules/config/nix.nix keeps https://cache.nixos.org/ (mkAfter)
      # and its key; Rot's caches, if any, are added to them.
      settings = {
        experimental-features = [
          "nix-command"
          "flakes"
        ];
        substituters = cfg.cache.substituters;
        trusted-public-keys = cfg.cache.trustedPublicKeys;
      };

      channel.enable = lib.mkDefault false;

      # Builds and downloads during `rot update` must not make the desktop
      # stutter: the daemon runs at batch CPU priority (yields to
      # interactive tasks, never starved) and the lowest best-effort I/O
      # priority. Upstream defaults: "other", best-effort level 4.
      daemonCPUSchedPolicy = lib.mkDefault "batch";
      daemonIOSchedClass = lib.mkDefault "best-effort";
      daemonIOSchedPriority = lib.mkDefault 7;
    };
  };
}
