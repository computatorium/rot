# Package manager: stable Lix (set `nix.package = pkgs.nix` for upstream
# Nix). The registry and NIX_PATH point at the system's pinned Nixpkgs, so
# channels are off. No automatic garbage collection; trusted users stay
# root only.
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

      # Added to cache.nixos.org, which upstream keeps.
      settings = {
        experimental-features = [
          "nix-command"
          "flakes"
        ];
        substituters = cfg.cache.substituters;
        trusted-public-keys = cfg.cache.trustedPublicKeys;
      };

      channel.enable = lib.mkDefault false;

      # Updates must not make the desktop stutter.
      daemonCPUSchedPolicy = lib.mkDefault "batch";
      daemonIOSchedClass = lib.mkDefault "best-effort";
      daemonIOSchedPriority = lib.mkDefault 7;
    };
  };
}
