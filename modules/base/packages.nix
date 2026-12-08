# Rot's own packages, built for this host's package set.
#
# The management command is wrapped with the system's Nix implementation
# (`nix.package`, Lix by default) and the rebuild tool NixOS builds against
# it (`system.build.nixos-rebuild`, nixos-rebuild-ng). Changing either never
# recompiles the crate; only the thin wrappers in pkgs/rot/wrappers.nix change.
#
# Installer images additionally get the installation tools from the same
# evaluation:
#   - nixos-install and nixos-generate-config come from `system.build`
#     (nixos/modules/installer/tools/tools.nix defines both unconditionally);
#   - nixos-enter is not exposed through `system.build` at this Nixpkgs
#     revision; tools.nix installs it as the plain package `pkgs.nixos-enter`,
#     which is used here too.
{
  config,
  lib,
  pkgs,
  ...
}:
{
  config.rot.packages = import ../../pkgs (
    {
      inherit pkgs;
      nix = config.nix.package;
      nixos-rebuild = config.system.build.nixos-rebuild;
    }
    // lib.optionalAttrs config.rot.installer.enable {
      inherit (config.system.build) nixos-install nixos-generate-config;
      nixos-enter = pkgs.nixos-enter;
    }
  );
}
