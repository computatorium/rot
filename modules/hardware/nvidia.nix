# NVIDIA driver choice (rot.hardware.nvidia):
#
#   open         open kernel modules, stable branch (Turing and newer)
#   proprietary  closed module, 580 branch (Maxwell to Volta and newer)
#   none         nouveau through Mesa (upstream default)
#
# `hardware.nvidia.branch` or `.package` picks another build. With PRIME bus
# IDs set (rot-install writes them for hybrid laptops) render offload is on:
# `nvidia-offload <program>`. Choosing the driver allows exactly its unfree
# packages by name.
{
  config,
  lib,
  ...
}:
let
  choice = config.rot.hardware.nvidia;
  prime = config.hardware.nvidia.prime;
  primeBusIds = prime.nvidiaBusId != "" && (prime.intelBusId != "" || prime.amdgpuBusId != "");
in
{
  config = lib.mkIf (choice != "none") {
    services.xserver.videoDrivers = [ "nvidia" ];
    hardware.graphics.enable = lib.mkDefault true;

    hardware.nvidia = {
      open = choice == "open";
      branch = lib.mkDefault (if choice == "open" then "stable" else "legacy_580");
      modesetting.enable = lib.mkDefault true;
      # Wayland sessions otherwise often resume to a black screen.
      powerManagement.enable = lib.mkDefault true;
      powerManagement.finegrained = lib.mkDefault (choice == "open" && prime.offload.enable);

      # Above upstream's own `offload.enable = mkDefault reverseSync.enable`,
      # which agrees whenever both apply.
      prime.offload = lib.mkIf (primeBusIds && !prime.sync.enable) {
        enable = lib.mkOverride 900 true;
        enableOffloadCmd = lib.mkDefault true;
      };
    };

    nixpkgs.config.allowUnfreePackages = [
      "nvidia-x11"
      "nvidia-settings"
    ]
    ++ lib.optional (choice == "proprietary") "nvidia-kernel-modules";
  };
}
