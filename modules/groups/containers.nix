# Application group `containers`: rootless Podman with a `docker` command
# (a default; it conflicts with virtualisation.docker), name resolution on
# the default network, and Distrobox. On ARM64 only arm64 images run.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  enabled = config.rot.groups.containers.enable;
in
{
  config = lib.mkIf enabled {
    virtualisation.podman = {
      enable = lib.mkDefault true;
      dockerCompat = lib.mkDefault true;
      defaultNetwork.settings.dns_enabled = lib.mkDefault true;
    };

    environment.systemPackages = [ pkgs.distrobox ];
  };
}
