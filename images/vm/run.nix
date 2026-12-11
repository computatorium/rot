# `nix run .#vm`: starts the ready Rot desktop of images/vm in QEMU.
#
# Hardware acceleration is KVM on Linux and Hypervisor.framework (HVF) on
# macOS; without it QEMU falls back to software emulation (TCG), which works
# but is much slower, and this says so first. The virtual disk keeps the
# home directory and settings between runs in
# $XDG_STATE_HOME/rot/vm/rot-<system>.qcow2 (delete it to start over);
# NIX_DISK_IMAGE chooses another file. QEMU_OPTS adds QEMU options (for
# example `-m 8192 -smp 8`), QEMU_KERNEL_PARAMS kernel parameters.
{
  lib,
  stdenv,
  writeShellApplication,
  vm,
  guestSystem,
}:
writeShellApplication {
  name = "rot-vm";
  meta = {
    description = "Run Rot as a QEMU virtual machine";
    mainProgram = "rot-vm";
  };
  text = ''
    state=''${XDG_STATE_HOME:-$HOME/.local/state}/rot/vm
    mkdir -p "$state"
    export NIX_DISK_IMAGE=''${NIX_DISK_IMAGE:-$state/rot-${guestSystem}.qcow2}

    ${
      if stdenv.hostPlatform.isDarwin then
        ''
          if [ "$(sysctl -n kern.hv_support 2>/dev/null)" != 1 ]; then
            echo "rot-vm: Hypervisor.framework is not available; QEMU uses software emulation, which is much slower." >&2
          fi
        ''
      else
        ''
          if [ ! -e /dev/kvm ]; then
            echo "rot-vm: /dev/kvm does not exist (no hardware virtualization, or it is off in the firmware settings); QEMU uses software emulation, which is much slower." >&2
          elif [ ! -r /dev/kvm ] || [ ! -w /dev/kvm ]; then
            echo "rot-vm: no access to /dev/kvm (add yourself to the kvm group); QEMU uses software emulation, which is much slower." >&2
          fi
        ''
    }
    echo "rot-vm: disk $NIX_DISK_IMAGE; user rot, password rot" >&2
    exec ${lib.getExe vm} "$@"
  '';
}
