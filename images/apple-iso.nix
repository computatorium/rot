# Rot recovery media for Apple Silicon Macs: an ARM64 EFI ISO written to a
# USB stick and started from the U-Boot of an installed Rot (stop autoboot,
# `bootmenu -e`, choose the USB entry). It runs rot-install, whose repair
# mode mounts an existing installation and redeploys or opens a shell in it
# (docs/recovery.md); its manual installation path still works next to an
# Asahi "UEFI environment only" install. Rot itself is installed with the
# Asahi installer package (apple-silicon/default.nix).
#
#   nix build .#installer-apple     (on aarch64-linux, natively or through a
#                                    remote builder, see release/builders.nix)
#   => result/iso/rot-<version>-apple-silicon-recovery-aarch64-linux.iso
#
# Modelled on nixos-apple-silicon's iso-configuration/installer-configuration.nix.
# Shared with it through installer-common.nix: the upstream profiles base,
# installation-device and iso-image, EFI boot, terminus font, the
# `live.nixos.passwd` kernel parameter, ZFS off, no Nixpkgs channel copy.
# Unlike it, profiles/minimal.nix is not imported (see installer-common.nix).
# The other deviations are explained where they occur below.
{
  config,
  lib,
  rotFlake,
  ...
}:
let
  version = rotFlake.lib.release.version;
  crossBuilt = config.nixpkgs.buildPlatform.system != config.nixpkgs.hostPlatform.system;
in
{
  imports = [ ./installer-common.nix ];

  nixpkgs.hostPlatform = "aarch64-linux";

  # Selects modules/platforms/apple-silicon.nix: hardware.asahi.enable
  # (asserted there), NetworkManager's iwd Wi-Fi backend (wpa_supplicant
  # cannot do WPA3-SAE on the Broadcom chips in these Macs), the
  # Asahi kernel (whose initrd module list already includes usb-storage,
  # xhci-plat-hcd, usbhid and hid_generic for booting from USB), m1n1 and
  # U-Boot, and boot-time loading of the peripheral firmware from this
  # Mac's EFI system partition (the partition named by
  # /proc/device-tree/chosen/asahi,efi-system-partition). The firmware is
  # therefore available in the live system for Wi-Fi without being part of
  # the image.
  rot.platform = "apple-silicon";

  rot.installer.offline.reference = lib.mkDefault rotFlake.nixosConfigurations.macbook-pro-m1;

  image.baseName = lib.mkForce "rot-${version}-apple-silicon-recovery${
    lib.optionalString config.rot.installer.offline.enable "-offline"
  }-aarch64-linux";
  isoImage.volumeID = "rot-${version}-apple";

  # Deviations from the upstream Asahi installer, deliberately not copied:
  #
  # - hardware.asahi.setupAsahiSound stays at its default (on). The image
  #   then carries the same audio stack as installed systems, including
  #   speakersafetyd, so anything that plays sound on the live system does
  #   so with speaker protection.
  # - hardware.enableRedistributableFirmware stays on (set by
  #   installation-device.nix through installer/scan/not-detected.nix), so
  #   USB network adapters and other peripherals work during installation.
  #   Only redistributable firmware is in the image; Apple's peripheral
  #   firmware is loaded from the ESP at boot as described above.
  # - system.extraDependencies is not forced empty: the Asahi boot module
  #   already forces it to m1n1 and U-Boot so rot-install can install the
  #   boot payload without building it.
  # - polkit stays on (installation-device.nix enables it) except when the
  #   image is cross-built, see below.
  # - No wormhole-william, no cloned installer configuration: rot-install
  #   writes the host flake, and the Rot source is at /etc/rot/source.

  # Cross-building (an x86-64 build platform set through
  # nixpkgs.buildPlatform) avoids the slow or broken cross builds that the
  # upstream installer avoids. The default build is native aarch64, natively
  # or on a remote ARM64 builder, where none of this applies.
  nixpkgs.overlays = lib.optionals crossBuilt [
    (final: prev: {
      # pcsclite would require cross-compiling GObject introspection.
      libfido2 = prev.libfido2.override { withPcsclite = false; };
      # The OpenSSH test suite is slow under cross-compilation.
      openssh = prev.openssh.overrideAttrs (_: {
        doCheck = false;
      });
      # Translated manual pages need po4a and a large build closure.
      util-linux = prev.util-linux.override { translateManpages = false; };
      # The Go-based libcap tools do not cross-compile.
      libcap = prev.libcap.override { withGo = false; };
    })
  ];

  # Cross-built only: polkit's GObject introspection does not need to be
  # cross-compiled for an installer that runs as a sudo-capable user.
  # installation-device.nix enables polkit with a plain definition, so a
  # forced value is required to override it.
  security.polkit.enable = lib.mkIf crossBuilt (lib.mkForce false);
}
