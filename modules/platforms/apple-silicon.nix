# Apple Silicon Macs through nixos-apple-silicon (imported by
# nixosModules.default on every platform).
#
# The Asahi kernel, U-Boot/m1n1 boot payload, sound (asahi-audio DSP
# chain with speakersafetyd), GPU and video decoder integration come from
# the upstream module unchanged. Rot adds:
#   - explicit enablement on Apple Silicon only (and explicit `false` on PCs);
#   - an explicit firmware-loading choice;
#   - NetworkManager's iwd backend, Bluetooth on;
#   - safeguards for the early-boot payload m1n1/boot.bin.
#
# Power: the Asahi kernel supports only s2idle suspend, which logind uses
# without configuration; the upstream module selects the schedutil
# governor. System firmware (iBoot) is Apple's and is updated by macOS and
# the Asahi installer, not from Linux, so fwupd is not enabled here.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;
  isApple = cfg.platform == "apple-silicon";

  esp = config.boot.loader.efi.efiSysMountPoint;

  # m1n1 boot payload safeguard
  # ===========================
  #
  # Apple's firmware starts the stage-1 m1n1 inside this installation's
  # macOS stub, which chainloads `m1n1/boot.bin` from this installation's
  # ESP: the stage-2 m1n1, the device trees and U-Boot, built by
  # nixos-apple-silicon (modules/boot-m1n1) and installed as a
  # `boot.loader.systemd-boot.extraFiles` entry. A broken boot.bin means the
  # Mac cannot reach the Linux boot menu at all, so older generations do not
  # help; the payload has to be restored on the ESP.
  #
  # When the payload is replaced (systemd-boot-builder.py, at this Nixpkgs
  # revision): switch-to-configuration runs the new system's pre-switch
  # checks, then the boot loader installer; the installer updates
  # systemd-boot, writes entries, then deletes every previously installed
  # extra file (remove_extra_files) and copies the new ones
  # (copy-extra-files, `install -Dp`), and finally runs
  # `boot.loader.systemd-boot.extraInstallCommands`. The pre-switch checks
  # are the only upstream hook that runs before boot.bin is replaced, and
  # `system.build.installBootLoader` cannot be wrapped (types.unique). So:
  #
  #   m1n1/boot.bin.previous    written by the pre-switch check
  #                             `rot-m1n1-previous` for `boot`/`switch`: when
  #                             the payload about to be installed differs
  #                             from the one on the ESP, the current file is
  #                             copied here first. Reinstalling the same
  #                             payload never touches it.
  #   m1n1/boot.bin.known-good  written only by rot-m1n1-known-good.service,
  #                             which runs once per boot after
  #                             multi-user.target was reached, at idle
  #                             priority. Nothing rewrites boot.bin during
  #                             boot, so the ESP's boot.bin is the payload
  #                             stage-1 m1n1 chainloaded for this boot;
  #                             it is copied here when it differs (and seeds
  #                             the file on the first boot). If a boot loader
  #                             installation ran since boot (marker
  #                             /run/rot/m1n1-installed-since-boot, written
  #                             by the pre-switch check before the change and
  #                             by extraInstallCommands after it), the ESP no
  #                             longer holds the booted payload and the
  #                             service leaves known-good alone until the
  #                             next boot. A retried or failed update can
  #                             therefore never overwrite the only copy that
  #                             is known to boot.
  #
  # The builder deletes boot.bin before copying its replacement (and does so
  # on every installation, even when the payload is unchanged). A power cut
  # or a full ESP in that moment leaves no boot.bin; the two copies below
  # are what the Mac is restored from then.
  #
  # Copies go through a temporary file in m1n1/, are verified, flushed and
  # renamed over the target, then the ESP is synced. Both writers share a
  # lock in /run/rot and refuse to touch an ESP other than the one the
  # firmware reports in /proc/device-tree/chosen/asahi,efi-system-partition.
  # Only these two files are ever written: vendorfw/, the macOS stub, the
  # boot loader files and everything else on the ESP are left alone, and the
  # ESP is never formatted. Because this lives in the platform module, plain
  # `nixos-rebuild` and `rot` get the same protection. NIXOS_NO_CHECK=1 skips
  # pre-switch checks (and so the `.previous` copy) for one invocation.
  #
  # Restoring a payload
  # -------------------
  # If the Mac no longer reaches the boot menu after an update:
  #   1. Hold the power button and start macOS, or macOS Recovery (Options)
  #      if macOS is not installed.
  #   2. `diskutil list` and find this installation's EFI partition (the FAT
  #      "EFI" partition next to its stub, usually named after it), then
  #      `diskutil mount <identifier>`.
  #   3. In the mounted volume's m1n1 folder, copy `boot.bin.known-good` (or
  #      `boot.bin.previous` if that is the one you want) over `boot.bin`,
  #      e.g. `cp /Volumes/<ESP>/m1n1/boot.bin.known-good
  #      /Volumes/<ESP>/m1n1/boot.bin`; leave every other file as it is.
  #   4. `diskutil unmount <identifier>`, restart into Linux, choose a
  #      working generation and run `sudo nixos-rebuild boot` (or
  #      `rot rollback`) so the installed payload matches it again.
  # From Linux (installer media or a working system), mount the ESP and do
  # the same copy with `cp` as root.
  safeguard = pkgs.writeShellApplication {
    name = "rot-m1n1-safeguard";
    runtimeInputs = [
      pkgs.coreutils
      pkgs.diffutils
      pkgs.util-linux
    ];
    text = ''
      esp=${lib.escapeShellArg esp}
      m1n1_dir="$esp/m1n1"
      payload="$m1n1_dir/boot.bin"
      previous="$m1n1_dir/boot.bin.previous"
      known_good="$m1n1_dir/boot.bin.known-good"
      state_dir=/run/rot
      marker="$state_dir/m1n1-installed-since-boot"
      lock_file="$state_dir/m1n1.lock"
      dt_esp=/proc/device-tree/chosen/asahi,efi-system-partition

      log() {
        printf 'rot-m1n1: %s\n' "$*" >&2
      }

      die() {
        log "error: $*"
        exit 1
      }

      usage() {
        printf '%s\n' \
          "usage: rot-m1n1-safeguard keep-previous NEW-PAYLOAD ACTION" \
          "       rot-m1n1-safeguard mark-installed" \
          "       rot-m1n1-safeguard keep-known-good" >&2
        exit 2
      }

      digest() {
        sha256sum <"$1" | cut -d ' ' -f 1
      }

      take_lock() {
        mkdir -p "$state_dir"
        exec 9>>"$lock_file"
        if ! flock --timeout 120 9; then
          die "timed out waiting for $lock_file"
        fi
      }

      mark_installed() {
        if mkdir -p "$state_dir" && : >"$marker"; then
          return 0
        fi
        log "warning: could not record the boot payload change in $marker"
      }

      # Block device of the FAT file system mounted at the ESP mount point,
      # or nothing. Testing the directory first triggers an automount.
      esp_device() {
        if [ ! -d "$esp/" ]; then
          return 0
        fi
        findmnt --noheadings --first-only --output SOURCE --types vfat --mountpoint "$esp" || true
      }

      # Refuse to write to an ESP other than the one this Mac booted from.
      check_esp_identity() {
        local dev=$1 expected actual
        if [ ! -r "$dt_esp" ]; then
          log "the firmware did not report its boot ESP ($dt_esp); skipping the identity check of $esp"
          return 0
        fi
        expected=$(tr -d '\000' <"$dt_esp" | tr '[:upper:]' '[:lower:]')
        actual=$(blkid -c /dev/null -s PARTUUID -o value "$dev" | tr '[:upper:]' '[:lower:]') || actual=""
        if [ -z "$actual" ] || [ "$actual" != "$expected" ]; then
          die "$esp is $dev (PARTUUID ''${actual:-unknown}), but this Mac booted from the ESP with PARTUUID $expected; refusing to change boot payload copies there. Mount this installation's ESP at $esp, or set NIXOS_NO_CHECK=1 to skip pre-switch checks."
        fi
      }

      # Copy through a temporary file next to the target, verify and flush
      # it, then rename it over the target and sync the file system.
      copy_atomic() {
        local src=$1 dst=$2 tmp
        tmp="$(dirname "$dst")/.$(basename "$dst").tmp"
        rm -f "$tmp"
        if cp "$src" "$tmp" && sync "$tmp" && cmp -s "$src" "$tmp" && mv -f "$tmp" "$dst"; then
          sync --file-system "$dst" || log "warning: could not sync the file system of $dst"
          return 0
        fi
        rm -f "$tmp"
        return 1
      }

      keep_previous() {
        local new=$1 action=$2 dev
        case "$action" in
          boot | switch) ;;
          *) return 0 ;;
        esac
        if [ ! -f "$new" ]; then
          die "the new boot payload $new does not exist"
        fi
        dev=$(esp_device)
        if [ -z "$dev" ]; then
          log "no FAT file system is mounted at $esp; the boot loader installation will report this"
          return 0
        fi
        check_esp_identity "$dev"
        take_lock
        if [ ! -f "$payload" ]; then
          log "$payload does not exist; nothing to keep"
          mark_installed
          return 0
        fi
        if cmp -s "$payload" "$new"; then
          return 0
        fi
        # From here on the ESP no longer holds the payload that booted.
        mark_installed
        if ! copy_atomic "$payload" "$previous"; then
          die "could not save $payload as $previous (is the ESP full?). The boot payload was not replaced. Free space on the ESP and retry, or set NIXOS_NO_CHECK=1 to install without this copy."
        fi
        log "kept the current boot payload (sha256 $(digest "$previous")) as $previous"
      }

      keep_known_good() {
        local dev
        take_lock
        if [ -e "$marker" ]; then
          log "the boot payload was replaced since this boot; $known_good is updated after the next successful boot"
          return 0
        fi
        dev=$(esp_device)
        if [ -z "$dev" ]; then
          die "no FAT file system is mounted at $esp"
        fi
        check_esp_identity "$dev"
        if [ ! -f "$payload" ]; then
          die "$payload is missing although this boot used it; reinstall the boot loader with 'sudo nixos-rebuild boot' before the next restart"
        fi
        if [ -f "$known_good" ] && cmp -s "$payload" "$known_good"; then
          log "known-good boot payload is current (sha256 $(digest "$known_good"))"
          return 0
        fi
        if ! copy_atomic "$payload" "$known_good"; then
          die "could not write $known_good (is the ESP full?)"
        fi
        log "recorded the booted payload (sha256 $(digest "$known_good")) as $known_good"
      }

      case "''${1:-}" in
        keep-previous)
          [ "$#" -eq 3 ] || usage
          keep_previous "$2" "$3"
          ;;
        mark-installed)
          [ "$#" -eq 1 ] || usage
          mark_installed
          ;;
        keep-known-good)
          [ "$#" -eq 1 ] || usage
          keep_known_good
          ;;
        *)
          usage
          ;;
      esac
    '';
  };

  safeguardExe = lib.getExe safeguard;
in
{
  config = lib.mkMerge [
    {
      # Set on every platform: the asahi module is imported unconditionally
      # and warns when `hardware.asahi.enable` is left at its option default
      # (it compares the definition priority with mkOptionDefault). mkDefault
      # is a real definition, so neither platform warns, and hosts can still
      # override it.
      hardware.asahi.enable = lib.mkDefault isApple;
    }

    (lib.mkIf isApple {
      # Firmware: boot-time loading, the upstream-recommended mode at this
      # nixos-apple-silicon revision. The initrd unit
      # asahi-peripheral-firmware mounts this installation's ESP (by the
      # PARTUUID the firmware reports) and unpacks vendorfw/firmware.cpio,
      # which the Asahi installer writes from macOS. The firmware is private
      # and non-redistributable: it never enters the Nix store or a binary
      # cache, evaluation stays pure, and a firmware refresh from the Asahi
      # installer takes effect at the next boot without a rebuild.
      # Build-time loading (`peripheralFirmwareDirectory = <path>`) would
      # copy it into the store and is deliberately not offered.
      hardware.asahi.peripheralFirmwareDirectory = null;
      hardware.asahi.extractPeripheralFirmware = true;

      # Broadcom Wi-Fi in Apple machines needs iwd for WPA3 (SAE);
      # nixos-apple-silicon recommends iwd and uses it on its installer.
      networking.networkmanager.wifi.backend = lib.mkDefault "iwd";
    })

    # Backport of the nixos-unstable iwd module fix (not in nixos-26.11):
    # with NetworkManager's iwd backend, NetworkManager starts iwd over
    # D-Bus (the iwd module registers its D-Bus service), so iwd is not
    # started eagerly at boot, which races udev interface setup with the
    # DefaultInterface quirk; pkcs8_key_parser is needed for PKCS#8 keys in
    # enterprise Wi-Fi. `mkForce` is required because the upstream module
    # sets `wantedBy` at normal priority; remove this block when Rot moves to
    # a release that contains the upstream fix.
    (lib.mkIf
      (
        config.networking.networkmanager.enable && config.networking.networkmanager.wifi.backend == "iwd"
      )
      {
        systemd.services.iwd.wantedBy = lib.mkForce [ ];
        boot.kernelModules = [ "pkcs8_key_parser" ];
      }
    )

    (lib.mkIf isApple {
      assertions = [
        {
          assertion = config.hardware.asahi.enable;
          message = ''
            rot.platform = "apple-silicon" needs hardware.asahi.enable = true: the Asahi
            kernel, boot payload, firmware loading and audio integration are required
            platform support.
          '';
        }
        {
          # Boot-time loading is implemented with systemd stage-1 units.
          # Systemd is the only stage 1 at this Nixpkgs revision
          # (`boot.initrd.systemd.enable` was removed), so this checks that
          # the upstream units are actually part of the initrd.
          assertion = config.boot.initrd.systemd.services ? asahi-peripheral-firmware;
          message = ''
            Rot loads Apple Silicon peripheral firmware from the ESP at boot, but the
            initrd has no asahi-peripheral-firmware unit. Keep hardware.asahi.enable = true,
            hardware.asahi.extractPeripheralFirmware = true and
            hardware.asahi.peripheralFirmwareDirectory = null.
          '';
        }
        {
          assertion =
            config.boot.loader.systemd-boot.enable -> config.boot.loader.systemd-boot.xbootldrMountPoint == null;
          message = ''
            boot.loader.systemd-boot.xbootldrMountPoint is not supported on Apple Silicon:
            systemd-boot would install m1n1/boot.bin on the XBOOTLDR partition, but the
            stage-1 m1n1 only loads it from this installation's ESP.
          '';
        }
      ];
    })

    (lib.mkIf (isApple && !cfg.installer.enable) {
      # Every Apple Silicon Mac has a Bluetooth controller (its firmware
      # comes with the peripheral firmware above). bluetoothd is started by
      # bluetooth.target when the controller appears, so this costs nothing
      # before then. rot-install writes an explicit value when the user
      # changes it.
      hardware.bluetooth.enable = lib.mkDefault true;
    })

    (lib.mkIf (isApple && config.hardware.asahi.enable && !cfg.installer.enable) {
      system.preSwitchChecks.rot-m1n1-previous = ''
        ${safeguardExe} keep-previous ${config.system.build.m1n1} "$2"
      '';

      # Runs after every systemd-boot installation, also when pre-switch
      # checks were skipped: the ESP may now differ from the booted payload.
      boot.loader.systemd-boot.extraInstallCommands = ''
        ${safeguardExe} mark-installed
      '';

      systemd.services.rot-m1n1-known-good = {
        description = "Keep the booted Apple Silicon boot payload as m1n1/boot.bin.known-good";
        documentation = [ "file:///run/current-system/sw/share/doc/rot" ];
        wantedBy = [ "multi-user.target" ];
        # Starts only once the system is up; nothing waits for it.
        after = [ "multi-user.target" ];
        unitConfig.RequiresMountsFor = [ esp ];
        # Never re-run by switch-to-configuration: after a rebuild the ESP
        # may hold a payload that has not booted yet.
        restartIfChanged = false;
        serviceConfig = {
          Type = "oneshot";
          RemainAfterExit = true;
          ExecStart = "${safeguardExe} keep-known-good";
          Nice = 19;
          CPUSchedulingPolicy = "idle";
          IOSchedulingClass = "idle";
        };
      };
    })
  ];
}
