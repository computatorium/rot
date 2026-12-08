# Boot loader policy shared by both platforms.
#
# Both platforms boot through systemd-boot:
#   - PCs: UEFI firmware -> systemd-boot (modules/platforms/pc.nix lets it
#     register itself in the firmware boot order);
#   - Apple Silicon: m1n1 -> U-Boot, which provides the UEFI environment ->
#     systemd-boot. The asahi kernel module forces
#     `boot.loader.efi.canTouchEfiVariables = false` (U-Boot has no EFI
#     variable store), and modules/platforms/apple-silicon.nix adds the
#     m1n1 payload safeguards.
#
# Stage 1: at this Nixpkgs revision the scripted initrd is gone and systemd
# is the only stage 1 (`boot.initrd.systemd.enable` is a removed option;
# defining it is an evaluation error), which is exactly what the Apple
# boot-time peripheral firmware loading needs. Rot therefore sets nothing
# here; apple-silicon.nix asserts that the firmware units are present.
#
# Updates that cannot strand the system
# -------------------------------------
# systemd-boot-builder.py at this revision, in order: updates the
# systemd-boot binary, deletes the files of generations beyond
# `configurationLimit`, writes the new kernel, initrd and entry (each through
# a temporary file that is fsync'ed and renamed), rewrites loader.conf the
# same way, then replaces the extra files (m1n1/boot.bin on Apple Silicon)
# and syncs the ESP. If the ESP runs out of space, the failure comes before
# loader.conf changes: the previous default and every retained entry still
# boot, the update reports the error, and the next run deletes the partial
# temporary file.
#
# Automatic boot assessment (`bootCounting`, new in 26.11): new entries carry
# a try counter. systemd-boot counts each attempt down; when the booted
# system reaches boot-complete.target, systemd-bless-boot marks the entry
# good. An entry that uses up its tries is skipped and the newest good
# generation boots instead, so a generation whose kernel or initrd cannot
# bring up the system rolls back without anyone reaching the menu. Counting
# down renames the entry file through the firmware's file protocol; on
# firmware that cannot rename files on the ESP (U-Boot's support is not
# guaranteed) the counter does not run down and the menu remains the way
# back, with no other effect.
#
# Plymouth and the boot splash belong to modules/appearance/boot.nix.
#
# Installer images (`rot.installer.enable`) boot from ISO media with their
# own loader, so none of this applies there.
{
  config,
  lib,
  ...
}:
let
  cfg = config.rot;
in
{
  config = lib.mkIf (!cfg.installer.enable) {
    boot.loader = {
      systemd-boot = {
        enable = lib.mkDefault true;

        # Useful fallbacks without filling the ESP. Generations that share a
        # kernel and initrd share their files, but a run of updates gives
        # every entry its own pair, so the limit is sized for that case:
        #   - PC: bzImage (~12-15 MB) + initrd (~20-35 MB) per pair; 10 pairs
        #     fit the 1 GiB ESP rot-install creates and a 512 MB ESP reused
        #     from another system.
        #   - Apple Silicon: the arm64 kernel is an uncompressed `Image`
        #     (~40-50 MB) + initrd (~20-30 MB) per pair on the ~500 MB ESP
        #     the Asahi installer creates, which also holds vendorfw/, the
        #     m1n1 payload and its two safeguard copies.
        # Older generations stay on disk until collected and can still be
        # staged with `rot rollback` or `nixos-rebuild boot --rollback`.
        configurationLimit = lib.mkDefault (if cfg.platform == "apple-silicon" then 6 else 10);

        # Automatic fallback from generations that do not boot (see above).
        bootCounting.enable = lib.mkDefault true;

        # Editing the kernel command line from the menu gives a root shell
        # without authentication (init=/bin/sh); upstream recommends turning
        # it off. Recovery uses an older generation from the menu, or the
        # installer media's recovery mode.
        editor = lib.mkDefault false;
      };

      # Short, configurable menu interval. The menu stays reachable: hold
      # or press a key (Space on most firmware) while systemd-boot starts, or
      # set `boot.loader.timeout = null` to always show it.
      timeout = lib.mkDefault 2;
    };
  };
}
