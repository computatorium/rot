# x86-64 UEFI PCs.
#
# Upstream default kernel, standard redistributable firmware (CPU microcode
# comes from hardware-configuration.nix), systemd-boot registered in the
# firmware boot order, and fwupd for vendor firmware updates through LVFS
# (UEFI capsules are staged on the ESP and applied by the firmware at the
# next restart). bolt authorizes Thunderbolt devices. Special GPU
# drivers are an explicit choice (rot.hardware.nvidia,
# modules/hardware/nvidia.nix).
# `hardware.asahi.enable` is kept off on PCs by modules/platforms/apple-silicon.nix.
{
  config,
  lib,
  ...
}:
let
  cfg = config.rot;
in
{
  config = lib.mkIf (cfg.platform == "pc") (
    lib.mkMerge [
      {
        # Wi-Fi, Bluetooth, GPU and other device firmware that may be
        # redistributed. Detection alone is no proof of support, so the
        # broad standard set is kept instead of trimming to what the
        # installer saw.
        hardware.enableRedistributableFirmware = lib.mkDefault true;

        # Early CPU microcode is left to hardware-configuration.nix:
        # nixos-generate-config (which rot-install runs) writes
        # `hardware.cpu.<vendor>.updateMicrocode = lib.mkDefault
        # config.hardware.enableRedistributableFirmware;` for the detected
        # vendor only. Enabling both vendors here would prepend the other
        # vendor's uncompressed microcode archive (Intel's is several MB) to
        # every initrd on the ESP and read it at every boot for nothing.
      }

      (lib.mkIf (!cfg.installer.enable) {
        # systemd-boot (modules/base/boot.nix) adds itself to the firmware
        # boot order. Set to false on firmware with broken NVRAM handling
        # and use the removable fallback path instead.
        boot.loader.efi.canTouchEfiVariables = lib.mkDefault true;

        # fwupd is D-Bus activated; its metadata refresh is a timer that
        # wants network-online.target on its own schedule, never in the boot
        # or login path.
        services.fwupd.enable = lib.mkDefault true;

        # Thunderbolt device authorization (docks, eGPUs) for firmware set
        # to user authorization. bolt is started by udev when a Thunderbolt
        # controller exists; full desktops show it in their settings.
        services.hardware.bolt.enable = lib.mkDefault true;
      })
    ]
  );
}
