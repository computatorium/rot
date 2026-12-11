# Application group `virtual-machines`: libvirt with QEMU/KVM for the host
# architecture, UEFI firmware and swtpm, plus virt-manager on graphical
# desktops. Members of `libvirtd` manage VMs without a password. USB
# pass-through needs `virtualisation.spiceUSBRedirection.enable = true;`.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  g = import ./lib.nix { inherit config lib; };
  enabled = g.enabled "virtual-machines";
in
{
  config = lib.mkMerge [
    (lib.mkIf enabled {
      virtualisation.libvirtd = {
        enable = lib.mkDefault true;
        qemu = {
          package = lib.mkDefault pkgs.qemu_kvm;
          swtpm.enable = lib.mkDefault true;
        };
      };
    })

    (lib.mkIf (enabled && g.graphical) {
      programs.virt-manager.enable = lib.mkDefault true;
    })
  ];
}
