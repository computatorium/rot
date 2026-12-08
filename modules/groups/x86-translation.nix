# Application group `x86-translation` (ARM64 only): run selected x86-64
# programs on Apple Silicon.
#
#   - muvm runs a program in a libkrun microVM that uses 4K pages (Apple
#     Silicon kernels use 16K pages, which FEX and most x86-64 software
#     cannot run under directly). Inside the VM, muvm registers FEX for x86
#     and x86-64 ELF binaries through binfmt_misc, shares the host root file
#     system, /run/opengl-driver and the user's home, and forwards the GPU
#     through virtio-gpu native context to the Asahi Mesa driver. The
#     Nixpkgs wrapper puts FEX, passt, socat and dhcpcd on its PATH.
#   - FEX itself is installed for its tools (FEXBash, FEXConfig and the
#     RootFS fetcher). No binfmt registration is made on the host: on a
#     16K-page kernel it would send x86-64 binaries to an emulator that
#     cannot run them.
#
# There is no NixOS module for FEX or muvm at this revision; both are plain
# packages. modules/options.nix refuses the group on hosts other than
# aarch64-linux (catalog `platforms`). /dev/kvm is world-accessible through systemd's default udev
# rules, so no group membership is needed.
#
# Limitations (also shown by the installer):
#   - x86-64 programs need x86-64 libraries. NixOS provides none, so a FEX
#     root file system (an x86-64 distribution image, fetched per user with
#     FEX's RootFS fetcher into ~/.fex-emu, or passed with
#     `muvm --fex-image=...`) supplies them.
#   - Translation is slower than native code; anti-cheat and kernel-level
#     DRM do not work; not every program runs.
#   - The microVM has its own memory budget and a short startup cost.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  enabled = config.rot.groups.x86-translation.enable;
in
{
  config = lib.mkIf enabled {
    environment.systemPackages = with pkgs; [
      muvm
      fex
    ];
  };
}
