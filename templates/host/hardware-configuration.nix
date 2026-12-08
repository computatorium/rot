# Hardware scan and file systems.
#
# Replace the detection part with the output of
#
#   nixos-generate-config --no-filesystems --show-hardware-config
#
# run on the target machine, and point the file systems below at your
# partitions. Prefer UUIDs (`blkid`) over labels when several disks are
# present. rot-install writes this file itself, with file systems and LUKS
# devices by UUID.
{
  lib,
  pkgs,
  modulesPath,
  ...
}:
{
  imports = [ (modulesPath + "/installer/scan/not-detected.nix") ];

  # Storage and input drivers needed in stage 1 on common x86-64 PCs. The
  # Apple Silicon kernel modules come from the platform integration, so
  # nothing is added there.
  boot.initrd.availableKernelModules = lib.mkIf pkgs.stdenv.hostPlatform.isx86_64 [
    "nvme"
    "xhci_pci"
    "ahci"
    "usb_storage"
    "usbhid"
    "sd_mod"
  ];

  fileSystems."/" = {
    device = "/dev/disk/by-label/rot";
    fsType = "ext4";
  };

  # The EFI system partition. On Apple Silicon this is the ESP the Asahi
  # installer created for this installation; it holds the m1n1 payload and
  # vendor firmware and must never be reformatted.
  fileSystems."/boot" = {
    device = "/dev/disk/by-label/ESP";
    fsType = "vfat";
    options = [
      "fmask=0077"
      "dmask=0077"
    ];
  };

  # With an encrypted root (LUKS2), add for example:
  # boot.initrd.luks.devices.root.device = "/dev/disk/by-uuid/<luks-partition-uuid>";
  # and point fileSystems."/".device at /dev/mapper/root.
}
