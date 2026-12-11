# Apple Silicon Macs through nixos-apple-silicon (imported on every
# platform). Rot adds: enablement on Apple Silicon only, boot-time firmware
# loading from the ESP, NetworkManager's iwd backend, Bluetooth, and copies
# of the m1n1 boot payload. System firmware is updated from macOS.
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

  # The builder deletes m1n1/boot.bin before copying its replacement, and a
  # broken payload keeps the Mac from reaching the boot menu at all. So the
  # pre-switch check keeps the outgoing payload as boot.bin.previous, and
  # rot-m1n1-known-good keeps the payload that booted as boot.bin.known-good
  # (never after an installation since this boot). Both write only these two
  # files, atomically, and only on the ESP the firmware booted from.
  # Restoring: docs/recovery.md.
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
      # The asahi module warns when this is left at its option default.
      hardware.asahi.enable = lib.mkDefault isApple;
    }

    (lib.mkIf isApple {
      # Loaded from the ESP at boot: the non-redistributable firmware never
      # enters the store, and evaluation stays pure.
      hardware.asahi.peripheralFirmwareDirectory = null;
      hardware.asahi.extractPeripheralFirmware = true;

      # Broadcom Wi-Fi needs iwd for WPA3.
      networking.networkmanager.wifi.backend = lib.mkDefault "iwd";
    })

    # Backport of the nixos-unstable iwd fix: NetworkManager starts iwd over
    # D-Bus instead of racing udev at boot. Remove once upstream has it.
    (lib.mkIf
      (config.networking.networkmanager.enable && config.networking.networkmanager.wifi.backend == "iwd")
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
            config.boot.loader.systemd-boot.enable
            -> config.boot.loader.systemd-boot.xbootldrMountPoint == null;
          message = ''
            boot.loader.systemd-boot.xbootldrMountPoint is not supported on Apple Silicon:
            systemd-boot would install m1n1/boot.bin on the XBOOTLDR partition, but the
            stage-1 m1n1 only loads it from this installation's ESP.
          '';
        }
      ];
    })

    (lib.mkIf (isApple && !cfg.installer.enable) {
      hardware.bluetooth.enable = lib.mkDefault true;
    })

    (lib.mkIf (isApple && config.hardware.asahi.enable && !cfg.installer.enable) {
      system.preSwitchChecks.rot-m1n1-previous = ''
        ${safeguardExe} keep-previous ${config.system.build.m1n1} "$2"
      '';

      boot.loader.systemd-boot.extraInstallCommands = ''
        ${safeguardExe} mark-installed
      '';

      systemd.services.rot-m1n1-known-good = {
        description = "Keep the booted Apple Silicon boot payload as m1n1/boot.bin.known-good";
        documentation = [ "file:///run/current-system/sw/share/doc/rot" ];
        wantedBy = [ "multi-user.target" ];
        after = [ "multi-user.target" ];
        unitConfig.RequiresMountsFor = [ esp ];
        # After a rebuild the ESP may hold a payload that has not booted.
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
