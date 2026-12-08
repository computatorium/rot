# Rot for Apple Silicon Macs as an OS package for the Asahi installer.
#
#   nix build .#asahi-package     (on aarch64-linux, natively or through a
#                                  remote builder, see release/builders.nix)
#   => result/rot-<version>-apple-silicon-aarch64-linux.zip
#      result/installer_data.json
#
# The package holds a generic Rot system: the default desktop and settings,
# no machine profile, a host flake in /etc/nixos built from ./configuration.nix,
# ./hardware-configuration.nix and the rot.json and rot.nix of
# templates/host. It is the system's first generation.
#
# Package layout (asahi-installer src/osinstall.py, OSInstaller.install):
#
#   esp/      copied into the new EFI system partition (`source`):
#             m1n1/boot.bin (stage-2 m1n1, device trees and U-Boot, as
#             installed by the boot loader), systemd-boot as the removable
#             media loader and where bootctl installs it, and the kernel,
#             initrd and boot entry of this system, named as
#             systemd-boot-builder.py names them
#   root.img  ext4 file system written to the start of the root partition
#             (`image`)
#   rot.icns  boot picker icon of the macOS stub (`icon`)
#
# The installer adds vendorfw/ (`copy_firmware`) and asahi/
# (`copy_installer_data`) to the ESP and builds the stage-1 m1n1 with this
# ESP's PARTUUID and `chainload=<ESP>;m1n1/boot.bin`; U-Boot then starts
# systemd-boot from the ESP.
#
# First start:
#   1. rot-register-store loads the image's store registration, creates the
#      system profile and removes /nix-path-registration (once).
#   2. The root file system grows to fill its partition (autoResize).
#   3. The system starts in multi-user.target (kernel parameter of this
#      generation only), and rot-firstboot runs `rot-install --firstboot` on
#      tty1. Exit status 0 means Rot is configured: the new generation is
#      active and its graphical session is started. Anything else offers
#      to try again, a root shell, or powering off; setup starts again at
#      the next start of this generation.
{
  config,
  lib,
  pkgs,
  rotFlake,
  ...
}:
let
  release = rotFlake.lib.release;
  inherit (release) version;
  seed = import ../store-seed.nix { inherit lib pkgs rotFlake; };

  baseName = "rot-${version}-apple-silicon-aarch64-linux";
  packageFile = "${baseName}.zip";
  layout = {
    esp = "esp";
    image = "root.img";
    icon = "rot.icns";
  };

  hostName = "rot";
  hostFiles = {
    "configuration.nix" = ./configuration.nix;
    "hardware-configuration.nix" = ./hardware-configuration.nix;
    "rot.json" = ../../templates/host/rot.json;
    "rot.nix" = ../../templates/host/rot.nix;
    "flake.nix" = pkgs.writeText "flake.nix" ''
      {
        description = "Rot host ${hostName}";

        inputs = {
          rot.url = ${builtins.toJSON release.flakeUrl};
          nixpkgs.follows = "rot/nixpkgs";
        };

        outputs =
          {
            self,
            rot,
            nixpkgs,
            ...
          }:
          {
            nixosConfigurations."${hostName}" = rot.lib.mkSystem {
              system = "aarch64-linux";
              platform = "apple-silicon";
              hostName = "${hostName}";
              hostSource = self;
              inherit nixpkgs;
              modules = [
                ./configuration.nix
                ./hardware-configuration.nix
                ./rot.nix
              ];
            };
          };
      }
    '';
  };

  hostSource = pkgs.runCommand "rot-host-source" { } ''
    mkdir -p $out
    ${lib.concatStrings (
      lib.mapAttrsToList (name: file: ''
        install -m 0644 ${file} $out/${name}
      '') hostFiles
    )}
  '';

  byUuid = mountPoint: lib.removePrefix "/dev/disk/by-uuid/" config.fileSystems.${mountPoint}.device;
  rootUuid = byUuid "/";
  espUuid = byUuid config.boot.loader.efi.efiSysMountPoint;
  espVolumeId = "0x" + lib.toLower (lib.replaceStrings [ "-" ] [ "" ] espUuid);

  rootImage = pkgs.callPackage (pkgs.path + "/nixos/lib/make-ext4-fs.nix") {
    storePaths = [ config.system.build.toplevel ] ++ seed.flakeSources ++ seed.finalizationTools;
    volumeLabel = "rot";
    uuid = rootUuid;
    populateImageCommands = ''
      mkdir -p ./files/etc/nixos
      for file in ${hostSource}/*; do
        install -m 0644 "$file" ./files/etc/nixos/
      done
    '';
  };

  sdBoot = config.boot.loader.systemd-boot;
  timeout = if config.boot.loader.timeout == null then "menu-force" else toString config.boot.loader.timeout;

  espTree =
    pkgs.runCommand "${baseName}-esp"
      {
        nativeBuildInputs = [ pkgs.jq ];
        spec = "${config.system.build.toplevel}/boot.json";
      }
      ''
        nixos=EFI/nixos

        if ! jq -e '(."org.nixos.bootspec.v1".initrdSecrets == null)
              and ((."org.nixos.extra-initrd.v1".paths // []) == [])
              and (."org.nixos.specialisation.v1" == {})' "$spec" >/dev/null; then
          echo "asahi-package: the image system must have no initrd secrets, extra initrds or specialisations" >&2
          exit 1
        fi

        # systemd-boot-builder.py boot_path(): <store dir>[-<file name>].efi
        efi_name() {
          local path rel dir
          path=$(readlink -f "$1")
          rel=''${path#${builtins.storeDir}/}
          dir=''${rel%%/*}
          if [ "$rel" = "$dir" ]; then
            echo "$dir.efi"
          else
            echo "$dir-''${path##*/}.efi"
          fi
        }

        add_boot_file() {
          local name
          name=$(efi_name "$1")
          install -D -m 0644 "$1" "$out/$nixos/$name"
          echo "/$nixos/$name"
        }

        kernel=$(add_boot_file "$(jq -r '."org.nixos.bootspec.v1".kernel' "$spec")")
        initrd=$(add_boot_file "$(jq -r '."org.nixos.bootspec.v1".initrd' "$spec")")
        devicetree=$(jq -r '."org.nixos.systemd-boot".devicetree // empty' "$spec")
        if [ -n "$devicetree" ]; then
          devicetree=$(add_boot_file "$devicetree")
        fi

        {
          echo "title ${config.system.nixos.distroName}"
          jq -r '"version Generation 1 " + ."org.nixos.bootspec.v1".label' "$spec"
          echo "linux $kernel"
          echo "initrd $initrd"
          jq -r '"options " + (["init=" + ."org.nixos.bootspec.v1".init] + ."org.nixos.bootspec.v1".kernelParams | join(" "))' "$spec"
          if [ -n "$devicetree" ]; then
            echo "devicetree $devicetree"
          fi
          jq -r '"sort-key " + (."org.nixos.systemd-boot".sortKey // "nixos")' "$spec"
        } > entry.conf
        entry=nixos-$(sha256sum < entry.conf | cut -d ' ' -f 1).conf
        install -D -m 0644 entry.conf "$out/loader/entries/$entry"

        {
          echo "timeout ${timeout}"
          echo "default $entry"
          ${lib.optionalString (!sdBoot.editor) ''echo "editor 0"''}
          echo "console-mode ${sdBoot.consoleMode}"
        } > loader.conf
        install -D -m 0644 loader.conf "$out/loader/loader.conf"

        boot_efi=${config.systemd.package}/lib/systemd/boot/efi/systemd-bootaa64.efi
        install -D -m 0644 "$boot_efi" "$out/EFI/systemd/systemd-bootaa64.efi"
        install -D -m 0644 "$boot_efi" "$out/EFI/BOOT/BOOTAA64.EFI"

        ${lib.concatStrings (
          lib.mapAttrsToList (name: file: ''
            install -D -m 0644 ${file} "$out/"${lib.escapeShellArg name}
            install -D -m 0644 /dev/null "$out/$nixos/.extra-files/"${lib.escapeShellArg name}
          '') sdBoot.extraFiles
        )}
        ${lib.concatStrings (
          lib.mapAttrsToList (name: text: ''
            install -D -m 0644 ${pkgs.writeText name text} "$out/loader/entries/"${lib.escapeShellArg name}
            install -D -m 0644 /dev/null "$out/$nixos/.extra-files/loader/entries/"${lib.escapeShellArg name}
          '') sdBoot.extraEntries
        )}
      '';

  icon = pkgs.runCommand "rot.icns" { nativeBuildInputs = [ pkgs.libicns ]; } ''
    png2icns $out ${
      lib.concatMapStringsSep " " (
        size: "${config.rot.packages.rot-branding}/share/rot/branding/png/rot-icon-${toString size}.png"
      ) [ 16 32 48 128 256 512 ]
    }
  '';

  installerData = pkgs.callPackage ./installer-data.nix {
    inherit version rootImage espVolumeId;
    package = packageFile;
    rootImageName = layout.image;
    espDir = layout.esp;
    inherit (layout) icon;
  };

  asahiPackage =
    pkgs.runCommand baseName
      {
        nativeBuildInputs = [ pkgs.zip ];
        passthru = {
          inherit rootImage espTree installerData;
          fileName = packageFile;
        };
      }
      ''
        mkdir -p work $out/nix-support
        cp -r ${espTree} work/${layout.esp}
        chmod -R u+w work
        ln -s ${rootImage} work/${layout.image}
        ln -s ${icon} work/${layout.icon}
        find work -exec touch -h -d '1980-01-01T00:00:00Z' {} +
        (
          cd work
          find ${layout.esp} ${layout.image} ${layout.icon} | LC_ALL=C sort |
            TZ=UTC zip -X -q -@ $out/${packageFile}
        )
        cp ${installerData} $out/installer_data.json
        echo "file zip $out/${packageFile}" >> $out/nix-support/hydra-build-products
        echo "file json $out/installer_data.json" >> $out/nix-support/hydra-build-products
      '';

  firstboot = pkgs.writeShellApplication {
    name = "rot-firstboot";
    runtimeInputs = [
      pkgs.coreutils
      config.systemd.package
    ];
    text = ''
      marker=/var/lib/rot/firstboot-complete

      start_session() {
        systemctl start --no-block graphical.target
      }

      if [ -e "$marker" ]; then
        start_session
        exit 0
      fi

      while true; do
        status=0
        ${lib.getExe config.rot.packages.rot-install} --firstboot || status=$?
        if [ "$status" -eq 0 ]; then
          mkdir -p "$(dirname "$marker")"
          touch "$marker"
          start_session
          exit 0
        fi
        echo
        echo "Rot setup did not finish (status $status)."
        echo
        echo "  Enter  try again"
        echo "  s      open a root shell; setup starts again when it exits"
        echo "  p      power off; setup starts again at the next start"
        echo
        choice=p
        read -r -p "> " choice || true
        case "$choice" in
          s | S) bash -l || true ;;
          p | P)
            systemctl poweroff
            exit 0
            ;;
        esac
      done
    '';
  };
in
{
  imports = [
    ./configuration.nix
    ./hardware-configuration.nix
    ../../templates/host/rot.nix
  ];

  nixpkgs.hostPlatform = "aarch64-linux";
  rot.platform = "apple-silicon";
  rot.host.source = hostSource;
  # Set explicitly: the default reads rot.json from rot.host.source, which
  # here is a build output.
  rot.settingsFile = ../../templates/host/rot.json;

  # This generation starts without the graphical session; rot-firstboot
  # starts it once Rot is configured.
  boot.kernelParams = [ "systemd.unit=multi-user.target" ];

  # rot-install's text sizes on the console (setfont ter-v16n ... ter-v32n).
  console.packages = [ pkgs.terminus_font ];

  system.build.asahiPackage = asahiPackage;

  assertions = [
    {
      assertion = release.flakeUrl != null;
      message = ''
        The Apple Silicon package needs the published location of this Rot
        release, because its host flake follows it. Set `flakeUrl` in
        release/release.nix (release/prepare.sh does this).
      '';
    }
    {
      assertion = config.system.stateVersion == release.stateVersion;
      message = "images/apple-silicon/configuration.nix sets system.stateVersion = \"${config.system.stateVersion}\", but this release's stateVersion is \"${release.stateVersion}\".";
    }
    {
      assertion =
        builtins.match "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}" rootUuid != null
        && builtins.match "[0-9A-F]{4}-[0-9A-F]{4}" espUuid != null;
      message = "images/apple-silicon/hardware-configuration.nix must name the root file system and the ESP by /dev/disk/by-uuid/ (a lower-case UUID and a FAT volume ID like 76E1-E7C9).";
    }
    {
      assertion = config.boot.loader.systemd-boot.enable && !config.rot.installer.enable;
      message = "The Apple Silicon package is an installed system booted by systemd-boot.";
    }
  ];

  warnings = lib.optional (rotFlake.lib.sourceInfo.rev == null) ''
    This Apple Silicon package is built from an uncommitted or non-Git
    source tree, so its catalog carries no revision and the first start
    needs the network to lock the host flake. Build release packages from
    a clean commit (release/build.sh refuses otherwise).
  '';

  systemd.services.rot-register-store = {
    description = "Register the store paths of the Rot image";
    unitConfig = {
      DefaultDependencies = false;
      ConditionPathExists = "/nix-path-registration";
    };
    wantedBy = [ "sysinit.target" ];
    before = [
      "sysinit.target"
      "shutdown.target"
      "nix-daemon.socket"
      "nix-daemon.service"
    ];
    after = [ "local-fs.target" ];
    conflicts = [ "shutdown.target" ];
    restartIfChanged = false;
    serviceConfig = {
      Type = "oneshot";
      RemainAfterExit = true;
    };
    script = ''
      ${lib.getExe' config.nix.package.out "nix-store"} --load-db < /nix-path-registration
      touch /etc/NIXOS
      ${lib.getExe' config.nix.package.out "nix-env"} -p /nix/var/nix/profiles/system --set /run/current-system
      rm -f /nix-path-registration
    '';
  };

  # Type simple and no Before= dependencies: rot-install activates the new
  # generation while this runs, and switch-to-configuration waits for the
  # jobs it starts, so nothing it starts may wait for this unit. The unit
  # is not part of the new generation and must keep running through the
  # switch (X-StopOnRemoval).
  systemd.services.rot-firstboot = {
    description = "Set up Rot on its first start";
    wantedBy = [ "multi-user.target" ];
    after = [
      "rot-register-store.service"
      "systemd-user-sessions.service"
      "plymouth-quit-wait.service"
    ];
    path = [
      "/run/wrappers"
      "/run/current-system/sw"
    ];
    environment.TERM = "linux";
    restartIfChanged = false;
    unitConfig."X-StopOnRemoval" = false;
    serviceConfig = {
      ExecStart = lib.getExe firstboot;
      StandardInput = "tty";
      StandardOutput = "tty";
      StandardError = "tty";
      TTYPath = "/dev/tty1";
      TTYReset = true;
      TTYVHangup = true;
      TTYVTDisallocate = true;
    };
  };
}
