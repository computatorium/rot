# Application group `x86-translation` (ARM64 only): x86-64 programs through
# FEX inside a muvm microVM with 4K pages, with GPU forwarding to the Asahi
# driver. x86-64 programs need an x86-64 root file system, fetched per user
# with FEX's RootFS fetcher. Slower than native; anti-cheat does not work.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  enabled = config.rot.groups.x86-translation.enable;
in
{
  config = lib.mkIf enabled {
    environment.systemPackages = with pkgs; [
      muvm
      fex
    ];
  };
}
