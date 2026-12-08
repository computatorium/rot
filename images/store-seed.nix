# Store paths that let rot-install evaluate and build a Rot host without a
# network connection, shared by the installer images and the Apple Silicon
# package.
#
#   flakeSources       the Rot source and the sources of its inputs; with
#                      them in the store (registered with their NAR hashes)
#                      Nix resolves a host flake.lock seeded from the
#                      catalog's release data without fetching anything
#   finalizationTools  builders of the host-specific parts of a system
#                      (etc, initrd, boot loader scripts, closure
#                      registration) from cached components
{
  lib,
  pkgs,
  rotFlake,
}:
{
  flakeSources = [ rotFlake.outPath ] ++ lib.mapAttrsToList (_: input: input.outPath) rotFlake.inputs;

  finalizationTools = [
    pkgs.stdenvNoCC
    pkgs.busybox
    pkgs.makeInitrdNGTool
  ]
  ++ pkgs.jq.all;
}
