# Reference host: 13-inch M1 MacBook Pro (2020, J293) with the default Sway
# desktop.
#
# Built as `nixosConfigurations.macbook-pro-m1` from the Rot flake. The
# Asahi kernel, stage-1 modules, boot payload, firmware loading and audio
# come from the platform integration (modules/platforms/apple-silicon.nix
# and nixos-apple-silicon); the machine profile adds laptop power policy,
# the Retina panel scale and the Touch Bar. File systems are by label
# (`rot` for the ext4 root, `ESP` for the EFI system partition the Asahi
# installer created); real installations reference both by UUID.
{ ... }:
let
  release = import ../../release/release.nix;
in
{
  networking.hostName = "macbook-pro-m1";

  rot.hardware.machine = "apple-j293";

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
