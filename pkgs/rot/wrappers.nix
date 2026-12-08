# Wrappers that give the Rot binaries their packaged tools.
#
# The crate resolves helper programs from ROT_TOOLS_PATH first (direct
# argument-vector spawning, never a shell), then from PATH. Privileged steps
# go through the NixOS setuid wrapper named by ROT_SUDO.
{
  lib,
  runCommand,
  makeBinaryWrapper,
  rot-unwrapped,
  # Management command
  nix,
  nixos-rebuild,
  systemd,
  # Installer
  util-linux,
  gptfdisk,
  e2fsprogs,
  dosfstools,
  cryptsetup,
  parted,
  kbd,
  networkmanager,
  pciutils,
  usbutils,
  coreutils,
  nixos-install ? null,
  nixos-generate-config ? null,
  nixos-enter ? null,
}:
let
  wrap =
    {
      name,
      exe,
      tools,
      extra ? "",
    }:
    runCommand name
      {
        nativeBuildInputs = [ makeBinaryWrapper ];
        meta = rot-unwrapped.meta // {
          mainProgram = baseNameOf exe;
        };
        passthru.unwrapped = rot-unwrapped;
      }
      ''
        mkdir -p $out/bin
        makeBinaryWrapper ${exe} $out/bin/${baseNameOf exe} \
          --set ROT_TOOLS_PATH ${lib.makeBinPath tools} \
          --set-default ROT_SUDO /run/wrappers/bin/sudo ${extra}
        if [ -d ${rot-unwrapped}/share ]; then
          ln -s ${rot-unwrapped}/share $out/share
        fi
      '';
in
{
  rot = wrap {
    name = "rot-${rot-unwrapped.version}";
    exe = "${rot-unwrapped}/bin/rot";
    tools = [
      nix
      nixos-rebuild
      systemd
      coreutils
    ];
  };

  rot-install = wrap {
    name = "rot-install-${rot-unwrapped.version}";
    exe = "${rot-unwrapped.installer}/bin/rot-install";
    tools = lib.filter (p: p != null) [
      nix
      nixos-install
      nixos-generate-config
      nixos-enter
      systemd
      util-linux
      gptfdisk
      e2fsprogs
      dosfstools
      cryptsetup
      parted
      kbd
      networkmanager
      pciutils
      usbutils
      coreutils
    ];
  };
}
