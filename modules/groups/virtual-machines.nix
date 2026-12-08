# Application group `virtual-machines`: libvirt with QEMU/KVM, and
# virt-manager on graphical desktops. Works without a graphical session
# (`virsh`, `virt-install` through libvirt's own tools).
#
#   - QEMU is `qemu_kvm`: the host architecture only (x86-64 plus i386 on
#     PCs, aarch64 on Apple Silicon) instead of every emulated target.
#   - UEFI firmware: at this revision all OVMF/AAVMF images shipped with
#     QEMU are exposed to libvirt by default (the former `qemu.ovmf`
#     submodule is removed and asserted against), so no option is needed.
#   - swtpm provides emulated TPM 2.0 devices (e.g. for Windows 11 guests).
#   - libvirtd is started at boot by the upstream units (to restore guests),
#     exits after 120 s without guests or clients (`--timeout 120`) and is
#     socket-activated again on the next client connection.
#
# Access: members of the `libvirtd` group manage system VMs without a
# password prompt (upstream polkit rule). The installer adds the
# administrator to `libvirtd`; other users authenticate as an administrator
# through polkit, or are added with `extraGroups = [ "libvirtd" ];`.
#
# USB pass-through from virt-manager needs the setuid SPICE helper
# (`virtualisation.spiceUSBRedirection.enable = true;`); it is not enabled
# by default because it lets local users open arbitrary USB devices.
#
# ARM64 (Apple Silicon): guests must be ARM64. KVM on Apple Silicon does not
# run x86-64 guests natively.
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
        enable = true;
        qemu = {
          package = lib.mkDefault pkgs.qemu_kvm;
          swtpm.enable = true;
        };
      };
    })

    (lib.mkIf (enabled && g.graphical) {
      programs.virt-manager.enable = true;
    })
  ];
}
