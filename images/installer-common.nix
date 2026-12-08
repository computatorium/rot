# Shared configuration of both Rot installer images (pc-iso.nix, apple-iso.nix).
#
# Exported as `nixosModules.installer`. It expects `rotFlake` (the Rot
# flake's `self`) in `specialArgs` and `nixosModules.default` in the same
# configuration, exactly as flake.nix builds `installer-pc` and
# `installer-apple`.
#
# Upstream profiles imported here, and why:
#
#   profiles/installation-device.nix  live user `nixos` with getty autologin,
#                                     passwordless sudo (wheelNeedsPassword =
#                                     false), polkit, NetworkManager, sshd that
#                                     needs a password or key first, trusted
#                                     Nix user, low-memory Nix settings
#   profiles/base.nix                 repair tools: gptfdisk, parted,
#                                     cryptsetup, efibootmgr, testdisk,
#                                     smartmontools, nvme-cli, vim, ...
#   installer/cd-dvd/iso-image.nix    the live ISO itself (squashfs store,
#                                     tmpfs root, GRUB EFI boot)
#
# Not imported:
#
#   installer/cd-dvd/installation-cd-base.nix  enables
#       `hardware.enableAllHardware`, which lists initrd modules that the
#       Asahi kernel does not build; pc-iso.nix enables it for PCs only.
#       Its remaining settings that Rot wants are restated below.
#   profiles/minimal.nix  its mkDefault values (documentation, xdg, udisks2,
#       default packages) would conflict with the same mkDefault choices in
#       Rot's base modules, and the live system then differs less from an
#       installed console-only Rot system. The console profile is already
#       small; documentation stays on so that `nixos-help`, man pages and
#       Rot's own docs (/run/current-system/sw/share/doc/rot) are available
#       offline during installation and recovery.
{
  config,
  lib,
  pkgs,
  modulesPath,
  rotFlake,
  ...
}:
let
  inherit (lib) mkOption types;

  cfg = config.rot.installer;
  release = rotFlake.lib.release;
  sourceInfo = rotFlake.lib.sourceInfo;

  # The Rot source and the sources of its locked inputs. With these in the
  # image store (registered with their NAR hashes), Nix resolves a host
  # flake.lock seeded by rot-install from the catalog's release data without
  # fetching anything, and can evaluate the host configuration offline.
  # Deploying offline additionally needs the target system's closure, which
  # normally comes from the binary caches; `rot.installer.offline` stores a
  # reference host's closure in the image for that case.
  flakeSources = [
    rotFlake.outPath
    rotFlake.inputs.nixpkgs.outPath
    rotFlake.inputs.apple-silicon.outPath
  ];

  # Builders needed to finalize a host-specific system from cached
  # components (etc, initrd, boot loader scripts, closure registration).
  # installation-device.nix lists the same through system.extraDependencies,
  # but the Asahi boot module forces that option on Apple images, so the
  # offline mode adds them to the image store directly.
  finalizationTools = [
    pkgs.stdenvNoCC
    pkgs.busybox
    pkgs.makeInitrdNGTool
  ]
  ++ pkgs.jq.all;
in
{
  imports = [
    (modulesPath + "/profiles/base.nix")
    (modulesPath + "/profiles/installation-device.nix")
    (modulesPath + "/installer/cd-dvd/iso-image.nix")
  ];

  options.rot.installer.offline = {
    enable = mkOption {
      type = types.bool;
      default = false;
      description = ''
        Store the complete system closure of `rot.installer.offline.reference`
        in the image. Off by default to keep the image small.

        With it, rot-install can deploy the reference configuration, and
        selections whose packages are contained in it, without a network
        connection. Host-specific parts (etc, initrd, boot loader files) are
        built locally with the finalization tools stored alongside.
        rot-install checks availability with substituters disabled before
        any storage change and explains the network requirement when
        something is missing.
      '';
    };

    reference = mkOption {
      type = types.nullOr types.raw;
      default = null;
      example = lib.literalExpression "rotFlake.nixosConfigurations.pc";
      description = ''
        The evaluated NixOS configuration (a `nixosConfigurations.<name>`
        value of the Rot flake) whose `system.build.toplevel` closure is
        stored in the image when `rot.installer.offline.enable` is set.
        Each installer image sets its platform's reference host.
      '';
    };
  };

  config = {
    assertions = [
      {
        assertion = release.flakeUrl != null;
        message = ''
          Rot installer images need the published location of this Rot
          release, because every installed host flake follows it.
          Set `flakeUrl` in release/release.nix (release/prepare.sh does
          this) to the repository and branch or tag of this release, for
          example "github:<owner>/<repo>/<branch>". No installer may point
          at an invented location.
        '';
      }
      {
        # rot-install keeps its interface unprivileged and elevates single
        # steps through the NixOS sudo wrapper (ROT_SUDO). It must never
        # stop at a password prompt on the live system.
        assertion = config.security.sudo.enable && !config.security.sudo.wheelNeedsPassword;
        message = "Rot installer images need passwordless sudo for the `nixos` user (profiles/installation-device.nix provides it); something disabled security.sudo or wheelNeedsPassword.";
      }
      {
        assertion = builtins.elem "wheel" config.users.users.nixos.extraGroups;
        message = "The installer's live user `nixos` must be in the wheel group to elevate installer steps.";
      }
      {
        assertion = cfg.offline.enable -> cfg.offline.reference != null;
        message = "rot.installer.offline.enable needs rot.installer.offline.reference (a Rot nixosConfigurations value).";
      }
      {
        assertion =
          cfg.offline.reference == null
          || cfg.offline.reference.config.nixpkgs.hostPlatform.system == pkgs.stdenv.hostPlatform.system;
        message = "rot.installer.offline.reference must be a configuration for ${pkgs.stdenv.hostPlatform.system}, the architecture of this installer image.";
      }
    ];

    warnings = lib.optional (sourceInfo.rev == null) ''
      This Rot installer image is built from an uncommitted or non-Git
      source tree, so its catalog carries no revision. rot-install will need
      the network to lock the host's Rot input. Build release images from a
      clean commit (release/build.sh refuses otherwise).
    '';

    # Installer mode of the Rot modules: ISO boot instead of systemd-boot,
    # no management state, console profile. Every group then defaults off.
    rot.installer.enable = true;
    rot.desktop = "console";

    # No Plymouth on the live system: boot messages stay visible and the
    # console is immediately usable.
    rot.boot.splash = false;

    # Rot installs ext4 (optionally on LUKS2) only. profiles/base.nix turns
    # ZFS on by default; it would add closure size and build risk against
    # non-LTS kernels such as the Asahi kernel.
    boot.supportedFilesystems.zfs = false;

    # Rot installs through flakes (`nixos-install --flake`). The channel
    # copy of Nixpkgs from installer/cd-dvd/channel.nix would duplicate the
    # flake's Nixpkgs source; the flake registry entry that nixosSystem sets
    # (nixpkgs.flake.source) already points `nixpkgs` at the pinned source.
    system.installer.channel.enable = false;

    # clone-config.nix would write a /etc/nixos/configuration.nix that
    # rebuilds a plain NixOS installer from <nixpkgs/nixos/...> paths, not
    # this image. Rot's sources are linked at /etc/rot/source instead.
    installer.cloneConfig = false;

    # The live system boots from the ISO only; installed-system file systems
    # never apply here.
    swapDevices = lib.mkImageMediaOverride [ ];
    fileSystems = lib.mkImageMediaOverride config.lib.isoFileSystems;
    boot.initrd.luks.devices = lib.mkImageMediaOverride { };

    # Both images are EFI images (U-Boot provides UEFI on Apple Silicon).
    isoImage.makeEfiBootable = true;
    # The squashfs compression is the upstream default (zstd).

    # Terminus provides the installer's text-size choices on the local
    # console (setfont ter-v16n / ter-v24n / ter-v32n).
    console.packages = [ pkgs.terminus_font ];

    # Same as installation-cd-base.nix: `live.nixos.passwd=<password>` on
    # the kernel command line sets a password for `nixos`, for installing
    # over SSH.
    boot.postBootCommands = ''
      for o in $(</proc/cmdline); do
        case "$o" in
          live.nixos.passwd=*)
            set -- $(IFS==; echo $o)
            echo "nixos:$2" | ${pkgs.shadow}/bin/chpasswd
            ;;
        esac
      done
    '';

    environment.systemPackages = [ config.rot.packages.rot-install ];

    environment.etc = {
      # Serializable catalog projection with the release lock data that
      # rot-install uses to seed the host flake.lock.
      "rot/catalog.json".source = pkgs.writeText "rot-catalog.json" rotFlake.lib.catalogJson;
      # Read-only Rot source of this release, for reference and recovery.
      "rot/source".source = rotFlake.outPath;
    };

    isoImage.storeContents =
      flakeSources
      ++ lib.optionals cfg.offline.enable (
        [ cfg.offline.reference.config.system.build.toplevel ] ++ finalizationTools
      );

    # Start the installer once per boot on the first console. The marker
    # lives in /run, which is empty after every boot; mkdir is atomic, so a
    # second login on tty1 (after exiting the installer) gets a plain shell.
    systemd.tmpfiles.rules = [ "d /run/rot-installer 0755 nixos users - -" ];

    programs.bash.loginShellInit = ''
      if [ "$USER" = nixos ] && [ "$(tty)" = /dev/tty1 ] \
        && mkdir /run/rot-installer/autostarted 2>/dev/null; then
        rot-install
        status=$?
        echo
        if [ "$status" -ne 0 ]; then
          echo "The Rot installer exited with status $status."
        else
          echo "The Rot installer has exited."
        fi
        echo "Run 'rot-install' to start it again. Other consoles: Alt+F2 to Alt+F6."
        unset status
      fi
    '';

    services.getty.helpLine = ''

      Run 'rot-install' to install Rot or to repair an existing installation.
      It starts automatically on the first console (Alt+F1).
    '';

    # Same default as installation-cd-base.nix; the live system keeps no state.
    system.stateVersion = lib.mkDefault lib.trivial.release;
  };
}
