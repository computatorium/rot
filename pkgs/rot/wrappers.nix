# Wrappers that give the Rot binaries their packaged tools.
#
# The crate resolves helper programs from ROT_TOOLS_PATH first (direct
# argument-vector spawning, never a shell), then from PATH. Privileged steps
# go through /run/wrappers/bin/sudo, or the program named by ROT_SUDO.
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
  ntfs3g,
  kbd,
  networkmanager,
  pciutils,
  coreutils,
  nixos-install ? null,
  nixos-generate-config ? null,
  nixos-enter ? null,
}:
let
  wrap =
    {
      program,
      output,
      tools,
    }:
    runCommand "${program}-${rot-unwrapped.version}"
      {
        nativeBuildInputs = [ makeBinaryWrapper ];
        meta = rot-unwrapped.meta // {
          mainProgram = program;
        };
        passthru.unwrapped = rot-unwrapped;
      }
      ''
        mkdir -p $out/bin
        makeBinaryWrapper ${output}/bin/${program} $out/bin/${program} \
          --set ROT_TOOLS_PATH ${lib.makeBinPath tools}
        if [ -d ${output}/share ]; then
          ln -s ${output}/share $out/share
        fi
      '';
in
{
  rot = wrap {
    program = "rot";
    output = rot-unwrapped.out;
    tools = [
      nix
      nixos-rebuild
      systemd
      coreutils
    ];
  };

  rot-install = wrap {
    program = "rot-install";
    output = rot-unwrapped.installer;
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
      ntfs3g
      kbd
      networkmanager
      pciutils
      coreutils
    ];
  };
}
