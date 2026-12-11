# Application group `gaming`: Steam (x86-64 only, its two unfree packages
# allowed by name; firewall openings stay closed), GameMode, MangoHud and
# vulkan-tools. x86-64 games on ARM64 need the `x86-translation` group.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  enabled = config.rot.groups.gaming.enable;
  # From the module option, not `pkgs`: this module also sets
  # nixpkgs.config, which `pkgs` itself depends on.
  isx86_64 = config.nixpkgs.hostPlatform.isx86_64;
in
{
  config = lib.mkMerge [
    (lib.mkIf enabled {
      programs.gamemode.enable = lib.mkDefault true;
      environment.systemPackages = [ pkgs.mangohud ];
    })

    (lib.mkIf (enabled && isx86_64) {
      programs.steam.enable = lib.mkDefault true;
      nixpkgs.config.allowUnfreePackages = [
        "steam"
        "steam-unwrapped"
      ];
    })

    (lib.mkIf (enabled && !isx86_64) {
      environment.systemPackages = [ pkgs.vulkan-tools ];
    })
  ];
}
