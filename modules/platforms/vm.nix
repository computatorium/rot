# Virtual machines (rot.platform = "vm"), x86-64 and ARM64 guests.
#
# Hypervisors: QEMU/KVM (virt-manager, GNOME Boxes, `nix run .#vm`), UTM
# with its QEMU or Apple Virtualization backend, QEMU with HVF on macOS,
# VirtualBox and VMware with UEFI firmware (docs/vm.md). The guest uses the
# upstream kernel's in-tree drivers: virtio block/SCSI/input/GPU next to
# NixOS's default stage-1 set (AHCI, NVMe, USB and PS/2 keyboards), and the
# bochs, qxl and vmwgfx display adapters, which udev loads after stage 1.
#
#   - No device firmware or CPU microcode: the hypervisor owns both, and
#     linux-firmware alone is several hundred MB of closure. NixOS leaves
#     both off unless enabled; nixos-generate-config enables them only on
#     bare metal (installer/scan/not-detected.nix and updateMicrocode), and
#     the vmVariant of a PC keeps its host's setting.
#   - qemu-guest-agent and spice-vdagentd start only when the hypervisor
#     offers their channel (udev and a unit condition), so they cost nothing
#     elsewhere.
#   - EFI variables are not touched: systemd-boot is also installed at the
#     removable-media path EFI/BOOT/BOOT{X64,AA64}.EFI and is found there
#     when a hypervisor resets or never stored NVRAM (UTM imports, GNOME
#     Boxes).
#   - wlroots compositors draw a software cursor (virtual GPUs often place
#     the hardware cursor plane wrongly or not at all) and accept Mesa's
#     software renderer when the virtual GPU has no 3D acceleration.
#
# `nixos-rebuild build-vm` and `build-vm-with-bootloader` of every Rot host
# use this platform with a virtio GPU, 4 GiB of memory and 4 cores; machine
# profile, NVIDIA driver and laptop policy are dropped there.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;
  catalog = import ../../catalog.nix;
  graphical = catalog.desktops.${cfg.desktop}.preset != "console";

  guest =
    { config, ... }:
    {
      rot.platform = lib.mkVMOverride "vm";
      rot.hardware = {
        machine = lib.mkVMOverride null;
        nvidia = lib.mkVMOverride "none";
        laptop = lib.mkVMOverride false;
        internalDisplay = lib.mkVMOverride null;
      };
      # The default root of a NixOS test VM is an unpartitioned disk.
      boot.growPartition = lib.mkIf config.virtualisation.useDefaultFilesystems (lib.mkVMOverride false);
      virtualisation = {
        memorySize = lib.mkDefault 4096;
        cores = lib.mkDefault 4;
        diskSize = lib.mkDefault 8192;
        qemu.options =
          if pkgs.stdenv.hostPlatform.isx86_64 then
            [
              "-vga none"
              "-device virtio-vga"
            ]
          else
            [ "-device virtio-gpu-pci" ];
      };
    };
in
{
  config = lib.mkMerge [
    (lib.mkIf (cfg.platform == "vm") (
      lib.mkMerge [
        {
          boot.initrd.availableKernelModules = [
            "virtio_pci"
            "virtio_mmio"
            "virtio_blk"
            "virtio_scsi"
            "virtio_input"
            "virtio_gpu"
          ];

          services.qemuGuest.enable = lib.mkDefault true;
        }

        (lib.mkIf (!cfg.installer.enable) {
          boot.loader.efi.canTouchEfiVariables = lib.mkDefault false;
        })

        (lib.mkIf graphical {
          services.spice-vdagentd.enable = lib.mkDefault true;
          environment.sessionVariables = {
            WLR_NO_HARDWARE_CURSORS = lib.mkDefault "1";
            WLR_RENDERER_ALLOW_SOFTWARE = lib.mkDefault "1";
          };
        })

        (lib.mkIf config.services.spice-vdagentd.enable {
          systemd.services.spice-vdagentd.unitConfig.ConditionPathExists =
            "/dev/virtio-ports/com.redhat.spice.0";
        })
      ]
    ))

    {
      virtualisation.vmVariant = guest;
      virtualisation.vmVariantWithBootLoader = guest;
    }
  ];
}
