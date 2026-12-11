# Disk layout of the Rot virtual machine image: a GPT disk with a 1 GiB EFI
# system partition labelled ESP and an ext4 root file system labelled rot.
# The root partition and file system grow at boot when the virtual disk is
# made larger (for example `qemu-img resize rot.qcow2 +50G`, or the disk
# size in UTM, virt-manager or GNOME Boxes). Drivers for virtual hardware
# come from Rot's `vm` platform.
{ ... }:
{
  fileSystems."/" = {
    device = "/dev/disk/by-label/rot";
    fsType = "ext4";
    autoResize = true;
  };

  fileSystems."/boot" = {
    device = "/dev/disk/by-label/ESP";
    fsType = "vfat";
    options = [
      "fmask=0077"
      "dmask=0077"
    ];
  };

  boot.growPartition = true;
}
