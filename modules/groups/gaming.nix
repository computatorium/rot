# Application group `gaming`: an architecture-aware gaming stack.
#
# x86-64:
#   - Steam (programs.steam) with its FHS runtime; Proton is managed by
#     Steam itself. Remote Play, dedicated-server and local game-transfer
#     firewall openings stay at their upstream default (closed); enable
#     `programs.steam.remotePlay.openFirewall` etc. explicitly when wanted.
#     The upstream module enables 32-bit graphics drivers and 32-bit
#     PipeWire ALSA support, and Steam controller/udev rules.
#   - Steam is unfree. Only the two Steam derivations are allowed, through
#     the additive `nixpkgs.config.allowUnfreePackages` list; unfree
#     software stays refused everywhere else.
#   - GameMode: the gamemoded user service is D-Bus activated when a game
#     requests it and changes CPU governor/scheduling only for that game's
#     lifetime; nothing changes system-wide while no game runs.
#   - MangoHud performance overlay (Vulkan/OpenGL layer, opt-in per game).
#
# ARM64 (Apple Silicon): Steam and nearly all commercial games are x86-64
# only, and x86-only packages are never installed here. The group provides
# the native part: GameMode, MangoHud and vulkan-tools (vulkaninfo,
# vkcube) for the Asahi Vulkan driver. Running x86-64 games is the separate
# `x86-translation` group (FEX inside muvm).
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
      programs.gamemode.enable = true;
      environment.systemPackages = [ pkgs.mangohud ];
    })

    (lib.mkIf (enabled && isx86_64) {
      programs.steam.enable = true;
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
