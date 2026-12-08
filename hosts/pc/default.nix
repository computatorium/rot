# Reference host: generic x86-64 UEFI PC with the default Sway desktop.
#
# Built as `nixosConfigurations.pc` from the Rot flake to check the default
# PC configuration end to end. It describes no particular machine: file
# systems are by label (`rot` for the ext4 root, `ESP` for the EFI system
# partition) and the stage-1 drivers are the common PC storage/USB set.
# Real installations live in /etc/nixos (templates/host, rot-install).
{ modulesPath, ... }:
let
  release = import ../../release/release.nix;
in
{
  imports = [ (modulesPath + "/installer/scan/not-detected.nix") ];

  networking.hostName = "pc";

  boot.initrd.availableKernelModules = [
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

  fileSystems."/boot" = {
    device = "/dev/disk/by-label/ESP";
    fsType = "vfat";
    options = [
      "fmask=0077"
      "dmask=0077"
    ];
  };

  time.timeZone = "UTC";
  i18n.defaultLocale = "en_US.UTF-8";
  console.keyMap = "us";
  services.xserver.xkb.layout = "us";

  users.users.rot = {
    isNormalUser = true;
    description = "Rot";
    extraGroups = [
      "wheel"
      "networkmanager"
    ];
  };

  rot.desktop = "sway";

  system.stateVersion = release.stateVersion;
}
