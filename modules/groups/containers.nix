# Application group `containers`: rootless Podman with a Docker-compatible
# command line, and Distrobox. Works without a graphical session.
#
#   - Podman (virtualisation.podman): daemonless; the API socket for
#     Docker-API clients is socket-activated by upstream units, so nothing
#     runs until a container or client is used.
#   - dockerCompat installs a `docker` command that runs Podman. It is a
#     default only, because it conflicts with virtualisation.docker.
#   - DNS on the default (rootful) bridge network, so containers on it
#     resolve each other by name. Rootless containers use their own
#     user-mode networking.
#   - Distrobox for mutable, distribution-flavoured toolboxes sharing the
#     home directory.
#
# Rootless operation needs subordinate UID/GID ranges. NixOS assigns them
# automatically to every `isNormalUser` account (users.users.<name>.
# autoSubUidGidRange defaults to true for normal users without explicit
# ranges), so accounts created by the installer need no extra settings and
# no group membership.
#
# ARM64 (Apple Silicon): only arm64 images run; x86-64 images are not
# emulated. The host uses 16K pages, so a few images whose software assumes
# 4K pages (for example some jemalloc builds) fail; the x86-translation
# group's muvm provides a 4K-page microVM for such cases.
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
      enable = true;
      dockerCompat = lib.mkDefault true;
      defaultNetwork.settings.dns_enabled = true;
    };

    environment.systemPackages = [ pkgs.distrobox ];
  };
}
