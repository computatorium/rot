# File systems of a freshly installed Rot on an Apple Silicon Mac.
#
# The Asahi installer writes Rot's root file system image into the partition
# it creates for Rot and formats this installation's EFI system partition
# with the volume ID below; the root file system grows to fill its partition
# on the first start. `rot-install --firstboot` then rewrites this file with
# a hardware scan of this Mac.
{ modulesPath, ... }:
{
  imports = [ (modulesPath + "/installer/scan/not-detected.nix") ];

  fileSystems."/" = {
    device = "/dev/disk/by-uuid/f68888ab-5bfe-489f-a4a4-498e3d9d5b45";
    fsType = "ext4";
    autoResize = true;
  };

  # This installation's EFI system partition. It holds the m1n1 boot payload
  # and the Mac's peripheral firmware and must never be reformatted.
  fileSystems."/boot" = {
    device = "/dev/disk/by-uuid/76E1-E7C9";
    fsType = "vfat";
    options = [
      "fmask=0077"
      "dmask=0077"
    ];
  };
}
