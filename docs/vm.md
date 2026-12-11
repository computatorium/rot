# Rot in a virtual machine

Rot runs as a guest on x86-64 and ARM64 hosts: Linux with KVM, macOS on
Apple Silicon (QEMU with Hypervisor.framework, or UTM), and the usual
desktop hypervisors with UEFI firmware. A virtual machine uses the `vm`
platform (`rot.platform = "vm"`, [modules/platforms/vm.nix](../modules/platforms/vm.nix)):
virtio drivers, the QEMU guest agent and the SPICE agent instead of device
firmware and CPU microcode.

There are three ways in:

| Way | For | Result |
|---|---|---|
| `nix run github:computatorium/rot#vm` | trying Rot from a machine that has Nix | a ready desktop in a QEMU window, user `rot`, password `rot` |
| the VM image (`vm-image`) | a long-lived VM in virt-manager, GNOME Boxes, UTM, VirtualBox, VMware | an installed Rot system that asks for its settings on the first start |
| the installer ISO in a VM | the same disk layout as a real PC, encryption | a normal installation |

## `nix run .#vm`

```sh
nix run github:computatorium/rot#vm
```

| Host | Guest | Acceleration |
|---|---|---|
| x86_64-linux | x86-64 | KVM |
| aarch64-linux | ARM64 | KVM |
| aarch64-darwin (Apple Silicon Mac) | ARM64 | Hypervisor.framework |

The guest is the same system as the VM image, with no first-start setup:
user `rot` with password `rot` is logged in to the default desktop (Sway).
The host's Nix store is shared into the guest, so nothing is copied and the
first run builds or downloads only what the host lacks. The virtual disk
keeps the home directory and system state between runs in
`~/.local/state/rot/vm/rot-<system>.qcow2`; delete it to start over.

| Variable | Effect |
|---|---|
| `QEMU_OPTS` | extra QEMU options, for example `QEMU_OPTS="-m 8192 -smp 8"` (the default is 4 GiB and 4 cores) |
| `QEMU_KERNEL_PARAMS` | extra kernel parameters |
| `NIX_DISK_IMAGE` | another disk file |

**KVM.** On Linux the runner checks `/dev/kvm` first. If it is missing,
enable virtualization (VT-x/AMD-V, or "SVM") in the firmware settings; if it
is not accessible, add yourself to the `kvm` group (NixOS:
`users.users.<you>.extraGroups = [ "kvm" ];`, other distributions:
`sudo usermod -aG kvm $USER`) and log in again. Without KVM, QEMU falls back
to software emulation (TCG) and says so; Rot works, but boots and draws
several times slower.

**macOS.** The guest is an aarch64-linux system, so Nix needs a Linux
builder to build it: nix-darwin's `nix.linux-builder.enable = true;` sets
one up, any other aarch64-linux remote builder works too. QEMU then runs
natively on macOS with Hypervisor.framework. Without a builder, use the VM
image in UTM instead (below). Intel Macs are not supported by `nix run`; the
x86-64 image runs there in UTM's QEMU backend.

**Your own hosts.** Every Rot host has the same kind of VM:
`nixos-rebuild build-vm --flake /etc/nixos#<host>` builds `./result/bin/run-<host>-vm`, the host's configuration on the `vm`
platform, without the machine profile, the NVIDIA driver or laptop power
policy. `build-vm-with-bootloader` adds systemd-boot and the Rot boot menu.

## The VM image

Each release ships both images (`rot-<version>-vm-x86_64-linux.qcow2` and
`rot-<version>-vm-aarch64-linux.qcow2`, listed with their SHA-256 in
`checksums.json`). To build one yourself:

```sh
nix build github:computatorium/rot#vm-image     # on x86_64-linux or aarch64-linux
```

`result/rot-<version>-vm-<system>.qcow2` is an installed Rot system for the
build machine's architecture (build the other with `--system` and a
matching remote builder). It is a GPT disk of 64 GiB virtual size, stored
sparse and compressed: a 1 GiB EFI system partition with systemd-boot at
the removable-media path (`EFI/BOOT/BOOTX64.EFI` or `BOOTAA64.EFI`), so any
UEFI firmware boots it without boot entries, and an ext4 root file system.
The root partition and file system grow at boot when you make the virtual
disk larger (`qemu-img resize rot.qcow2 +50G`, or the disk size setting of
the hypervisor).

The image boots only with **UEFI** firmware. Give it at least 2 CPU cores
and 4 GiB of memory, a virtio (or, where there is none, SATA or NVMe) disk,
and a virtio GPU where the hypervisor has one.

**First start.** Setup runs on the console: user name and password,
language, keyboard, time zone and desktop. It writes `/etc/nixos` (the
same files the installer writes, see [using-rot.md](using-rot.md)),
builds the system and starts the desktop. The image carries the Rot source
and its inputs, so a release image needs no network for the desktop it
ships; other desktops are downloaded. If setup stops, it offers to try
again, a root shell, or powering off, and starts again at the next boot.

### QEMU

```sh
qemu-system-x86_64 -machine q35,accel=kvm -cpu host -smp 4 -m 4G \
  -drive if=pflash,format=raw,readonly=on,file=$QEMU_SHARE/edk2-x86_64-code.fd \
  -drive file=rot.qcow2,if=virtio \
  -device virtio-vga -display gtk -nic user,model=virtio-net-pci \
  -device qemu-xhci -device usb-tablet
```

`$QEMU_SHARE` is QEMU's `share/qemu` directory (for example
`$(nix build --no-link --print-out-paths nixpkgs#qemu)/share/qemu`, or
`$(brew --prefix)/share/qemu` on macOS). On ARM64 use
`qemu-system-aarch64 -machine virt,accel=kvm` (`accel=hvf` on macOS),
`edk2-aarch64-code.fd` and `-device virtio-gpu-pci -device usb-kbd`.

### virt-manager

1. **File → New Virtual Machine → Import existing disk image**, choose the
   qcow2 file (copy it to `/var/lib/libvirt/images` for the system
   connection), and pick "Generic Linux" or a recent NixOS as the
   operating system.
2. Set memory and CPUs, tick **Customize configuration before install**.
3. **Overview → Firmware: UEFI**. This cannot be changed after the first
   start.
4. **Video: Virtio**. For 3D acceleration also tick **3D acceleration**
   under Video and set **Display Spice → Listen type: None, OpenGL** on;
   without it Rot uses Mesa's software renderer.
5. **Begin Installation** starts the VM.

The SPICE channel and the QEMU guest agent are there by default; Rot's
agents start when they see them (clipboard sharing works in X11 desktops).

### GNOME Boxes

**+ → Install from File** with the qcow2 image, then raise memory to 4 GiB
under **Customize**. Boxes runs on the same libvirt as virt-manager. If the
machine does not boot, it was created with BIOS firmware: open the machine
in virt-manager (connection "QEMU/KVM User session"), or create it there
with UEFI as above.

### UTM (macOS)

Use the image of the Mac's architecture: `aarch64-linux` on Apple Silicon,
`x86_64-linux` on Intel Macs.

- **QEMU backend:** **Create a New Virtual Machine → Virtualize → Linux**,
  leave the boot image empty, set memory and cores, then in the new
  machine's settings delete the empty drive and add **New Drive → Import**
  with the qcow2 file (VirtIO interface). Keep **UEFI Boot** on under
  **QEMU**.
  The display card `virtio-gpu-gl-pci` gives 3D acceleration, `virtio-gpu-pci`
  works everywhere.
- **Apple Virtualization backend** (Apple Silicon, tick **Use Apple
  Virtualization** in the Linux page): it reads raw disks only, so convert
  first, then import as above:

  ```sh
  qemu-img convert -O raw rot.qcow2 rot.img
  ```

### VirtualBox and VMware

x86-64 only. Convert the image, then create a "Linux, Other Linux (64-bit)"
machine with the disk attached to a **SATA** or **NVMe** controller and
**EFI** firmware (VirtualBox: **System → Enable EFI**; VMware: **Options →
Advanced → Firmware type: UEFI**):

```sh
qemu-img convert -O vdi rot.qcow2 rot.vdi       # VirtualBox
qemu-img convert -O vmdk rot.qcow2 rot.vmdk     # VMware Workstation and Fusion
```

VirtualBox's display adapter is **VMSVGA**; leave 3D acceleration off. The
image uses the kernel's in-tree drivers there (vmwgfx, AHCI, e1000) and no
guest additions; an installation from the ISO in VirtualBox also gets
VirtualBox's guest additions, which `nixos-generate-config` turns on.

## Installing with the ISO in a VM

Boot the installer ISO in a UEFI virtual machine with an empty virtual
disk. `rot-install` recognizes the hypervisor (`systemd-detect-virt`, or
the firmware's DMI vendor), shows it under **Hardware → Detected**, and
chooses the `vm` platform. It suggests no machine profile and no laptop
features, and offers an NVIDIA driver only for a GPU passed through to the
VM. A VM started with BIOS firmware is refused with the steps to switch it
to UEFI. Under QEMU without acceleration it warns that the system will be
slow.

## In CI and NixOS tests

`nixosModules.vm` sets the `vm` platform; import it with
`nixosModules.default`:

```nix
pkgs.testers.runNixOSTest {
  name = "rot-console";
  nodes.machine = {
    imports = [ rot.nixosModules.default rot.nixosModules.vm ];
    rot.desktop = "console";
  };
  testScript = ''
    machine.wait_for_unit("multi-user.target")
    machine.succeed("test -f /etc/rot/release.json")
  '';
}
```

The `vm-x86_64` and `vm-aarch64` configurations in Rot's flake are the image
systems; `nix build .#nixosConfigurations.vm-x86_64.config.system.build.vm`
is the runner behind `nix run .#vm`.

## What differs from a real machine

- No device firmware and no CPU microcode updates: the host provides both.
- No fwupd, Thunderbolt, laptop power policy or "safe graphics" boot entry.
- The boot menu does not use EFI variables, so it survives hypervisors
  that reset them; it appears for two seconds, or hold Space while the VM
  starts.
- Window-manager desktops (Sway, Hyprland, i3, ...) draw a software cursor,
  since virtual GPUs often misplace the hardware cursor.
- Without 3D acceleration, graphics run on the CPU (Mesa llvmpipe): fine
  for desktop work, slow for games and video.
