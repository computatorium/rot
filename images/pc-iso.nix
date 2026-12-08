# Rot installer for x86-64 UEFI PCs: a live ISO for USB sticks and optical
# media.
#
#   nix build .#installer-pc        (on x86_64-linux)
#   => result/iso/rot-<version>-pc-x86_64-linux.iso
#      (rot-<version>-pc-offline-x86_64-linux.iso with the offline closure)
#
# Offline deployment of the reference host (Sway, default groups) can be
# added with `rot.installer.offline.enable = true;` (see docs/release.md for
# the build command); it is off by default to keep the image small.
{
  config,
  lib,
  pkgs,
  rotFlake,
  ...
}:
let
  version = rotFlake.lib.release.version;
in
{
  imports = [ ./installer-common.nix ];

  nixpkgs.hostPlatform = "x86_64-linux";
  rot.platform = "pc";

  rot.installer.offline.reference = lib.mkDefault rotFlake.nixosConfigurations.pc;

  # Offline deployment builds the host's initrd locally. Early microcode is
  # prepended there by the host's hardware-configuration.nix for its own
  # CPU vendor; the archive is a build input of the initrd, not part of any
  # system closure, so both vendors' packages are stored in the image.
  isoImage.storeContents = lib.mkIf config.rot.installer.offline.enable [
    pkgs.microcode-intel
    pkgs.microcode-amd
  ];

  # Unknown target hardware: all storage, input and USB controller modules
  # in the initrd, as in upstream installation-cd-base.nix.
  hardware.enableAllHardware = true;

  # Boot. Rot installs UEFI systems only and rot-install refuses to install
  # when the live system was not booted through UEFI. The image keeps the
  # upstream BIOS (isolinux) boot entry anyway: it is what gives the hybrid
  # image its MBR, which some PC firmware needs to boot a USB stick at all,
  # and a machine started in legacy mode then reaches an installer that
  # explains how to restart in UEFI mode instead of a firmware error.
  # isoImage.makeBiosBootable keeps its upstream default (true on x86).
  isoImage.makeUsbBootable = true;

  # Image identity. iso-image.nix defines image.baseName with a plain
  # (normal-priority) definition naming it "nixos-..."; mkForce replaces
  # that single value.
  image.baseName = lib.mkForce "rot-${version}-pc${
    lib.optionalString config.rot.installer.offline.enable "-offline"
  }-x86_64-linux";

  # The volume label is how stage 1 finds the boot medium
  # (/dev/disk/by-label/<volumeID>); iso-image.nix asserts the ISO 9660
  # limit of 32 characters.
  isoImage.volumeID = "rot-${version}-pc";

  assertions = [
    {
      # The Asahi support module is part of nixosModules.default; its
      # `hardware.asahi.enable` option defaults to true and
      # modules/platforms/apple-silicon.nix turns it off on PCs.
      assertion = !config.hardware.asahi.enable;
      message = "The PC installer must not enable hardware.asahi (the Asahi kernel and boot payload are for Apple Silicon only).";
    }
  ];
}
