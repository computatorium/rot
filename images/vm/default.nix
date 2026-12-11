# Rot as a virtual machine, for x86-64 and ARM64 guests (docs/vm.md).
#
#   nix build .#vm-image   (on x86_64-linux or aarch64-linux, natively or
#                           through a remote builder)
#   => result/rot-<version>-vm-<system>.qcow2
#
#   nix run .#vm           (x86_64-linux, aarch64-linux, aarch64-darwin)
#   => a running Rot desktop in QEMU (images/vm/run.nix)
#
# The image is an installed Rot system on a GPT disk of 64 GiB virtual size
# (stored sparse and compressed): a 1 GiB EFI system partition with
# systemd-boot at the removable-media path, so any UEFI firmware boots it,
# and an ext4 root file system with a host flake in /etc/nixos built from
# ./configuration.nix, ./hardware-configuration.nix and the rot.json and
# rot.nix of templates/host. Its store carries the flake sources and the
# finalization tools, so the first start can lock and build offline when
# the image comes from a clean release commit. The first start runs
# `rot-install --firstboot` (images/firstboot.nix).
#
# `virtualisation.vmVariant` of this configuration is the ready desktop
# behind `nix run .#vm`: no first-start setup, user `rot` (password `rot`)
# logged in automatically, the Nix store shared from the host.
{
  config,
  lib,
  pkgs,
  rotFlake,
  ...
}:
let
  release = rotFlake.lib.release;
  system = pkgs.stdenv.hostPlatform.system;
  seed = import ../store-seed.nix { inherit lib pkgs rotFlake; };

  baseName = "rot-${release.version}-vm-${system}";
  hostName = "rot";

  hostFiles = {
    "configuration.nix" = ./configuration.nix;
    "hardware-configuration.nix" = ./hardware-configuration.nix;
    "rot.json" = ../../templates/host/rot.json;
    "rot.nix" = ../../templates/host/rot.nix;
    "flake.nix" = pkgs.writeText "flake.nix" (
      import ../host-flake.nix {
        inherit (release) flakeUrl;
        inherit hostName system;
        platform = "vm";
      }
    );
  };

  hostSource = pkgs.runCommand "rot-host-source" { } ''
    mkdir -p $out
    ${lib.concatStrings (
      lib.mapAttrsToList (name: file: ''
        install -m 0644 ${file} $out/${name}
      '') hostFiles
    )}
  '';

  image = import (pkgs.path + "/nixos/lib/make-disk-image.nix") {
    inherit
      lib
      config
      pkgs
      baseName
      ;
    name = baseName;
    format = "qcow2-compressed";
    partitionTableType = "efi";
    bootSize = "1024M";
    diskSize = 64 * 1024;
    label = "rot";
    copyChannel = false;
    additionalPaths = seed.flakeSources ++ seed.finalizationTools;
    contents = lib.mapAttrsToList (name: source: {
      inherit source;
      target = "/etc/nixos/${name}";
      mode = "0644";
    }) hostFiles;
  };
in
{
  imports = [
    ./configuration.nix
    ./hardware-configuration.nix
    ../../templates/host/rot.nix
    ../firstboot.nix
  ];

  rot.platform = "vm";
  rot.host.source = hostSource;
  # Set explicitly: the default reads rot.json from rot.host.source, which
  # here is a build output.
  rot.settingsFile = ../../templates/host/rot.json;
  rot.installer.firstBoot = true;

  system.build.vmImage = lib.extendDerivation true { fileName = "${baseName}.qcow2"; } image;

  virtualisation.vmVariant = {
    rot.installer.firstBoot = lib.mkVMOverride false;
    users.users.rot = {
      isNormalUser = true;
      description = "Rot";
      extraGroups = [
        "wheel"
        "networkmanager"
      ];
      initialPassword = "rot";
    };
    services.displayManager.autoLogin = {
      enable = true;
      user = "rot";
    };
  };

  assertions = [
    {
      assertion = release.flakeUrl != null;
      message = ''
        The Rot VM image needs the published location of this Rot release,
        because its host flake follows it. Set `flakeUrl` in
        release/release.nix (release/prepare.sh does this).
      '';
    }
    {
      assertion = config.system.stateVersion == release.stateVersion;
      message = "images/vm/configuration.nix sets system.stateVersion = \"${config.system.stateVersion}\", but this release's stateVersion is \"${release.stateVersion}\".";
    }
    {
      assertion = config.boot.loader.systemd-boot.enable && !config.rot.installer.enable;
      message = "The Rot VM image is an installed system booted by systemd-boot.";
    }
  ];

  warnings = lib.optional (rotFlake.lib.sourceInfo.rev == null) ''
    This Rot VM image is built from an uncommitted or non-Git source tree,
    so its catalog carries no revision and the first start needs the
    network to lock the host flake. Build release images from a clean
    commit (release/build.sh refuses otherwise).
  '';
}
