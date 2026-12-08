# NVIDIA driver choice (rot.hardware.nvidia). The installer offers it only
# for precisely identified GPUs; `none` keeps the upstream default (nouveau
# through Mesa) and changes nothing here.
#
#   open         NVIDIA's open kernel modules with the current stable branch
#                (`nvidiaPackages.stable`, the production branch at this
#                Nixpkgs revision). Turing (GTX 16xx, RTX 20xx) and newer.
#   proprietary  the closed kernel module for GPUs the open modules do not
#                support. Current branches no longer support Maxwell, Pascal
#                and Volta, so this uses the long-lived 580 branch
#                (`nvidiaPackages.legacy_580`, supported until Aug 2028),
#                which covers Maxwell through Volta as well as newer GPUs.
#                Kepler and older (legacy_470/legacy_390) are not offered;
#                they keep nouveau.
#
# The branch is a mkDefault, so `hardware.nvidia.branch` or
# `hardware.nvidia.package` in configuration.nix picks another driver
# build (taken from `config.boot.kernelPackages.nvidiaPackages`, so it
# matches the kernel).
#
# The driver is unfree. Choosing it is the explicit consent to exactly the
# unfree packages it needs, which are allowed by name through the additive
# `nixpkgs.config.allowUnfreePackages`; nothing else becomes unfree-allowed.
{
  config,
  lib,
  ...
}:
let
  choice = config.rot.hardware.nvidia;
in
{
  config = lib.mkIf (choice != "none") {
    services.xserver.videoDrivers = [ "nvidia" ];
    hardware.graphics.enable = lib.mkDefault true;

    hardware.nvidia = {
      open = choice == "open";
      branch = lib.mkDefault (if choice == "open" then "stable" else "legacy_580");
      # Kernel mode setting is required by Wayland compositors and gives
      # the driver its own framebuffer console (upstream default for >= 535,
      # stated so that it holds for every branch Rot selects).
      modesetting.enable = lib.mkDefault true;
      # Keep video memory across suspend. Without it Wayland sessions
      # commonly resume to a black screen or corrupted windows. With the
      # open modules of driver 595 and newer (the stable branch here) the
      # upstream module uses the kernel's suspend notifiers; with the 580
      # branch it installs NVIDIA's nvidia-suspend/resume/hibernate units,
      # as other distributions' NVIDIA packages do by default.
      powerManagement.enable = lib.mkDefault true;
    };

    # Names as `lib.getName` reports them: the driver and its userspace
    # (nvidia-x11), the closed kernel modules (nvidia-kernel-modules) and
    # nvidia-settings. The open kernel modules (nvidia-open) and
    # nvidia-persistenced are free software.
    nixpkgs.config.allowUnfreePackages = [
      "nvidia-x11"
      "nvidia-settings"
    ]
    ++ lib.optional (choice == "proprietary") "nvidia-kernel-modules";
  };
}
