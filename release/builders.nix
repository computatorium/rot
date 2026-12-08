# Optional ARM64 Linux builder for developers on x86-64.
#
# Rot's Apple Silicon outputs (installer-apple, the macbook-pro-m1 reference
# host, the Asahi kernel, m1n1, U-Boot) are built natively for
# aarch64-linux. This NixOS module lets an x86-64 NixOS machine hand those
# builds to a remote ARM64 Linux machine. It is not imported anywhere and
# provisions nothing; a developer imports it into their own configuration:
#
#   imports = [ "${rot}/release/builders.nix" ];   # rot: the Rot flake input
#   rot.builders.aarch64 = {
#     enable = true;
#     hostName = "<the builder's DNS name or address>";
#     sshUser = "nix-ssh";
#     sshKey = "/root/.ssh/<private key for the builder>";
#     maxJobs = <number of parallel jobs the builder takes>;
#   };
#
# Every value comes from the developer; there are no default hosts or keys.
# Builds run as root through the Nix daemon, so the key must be readable by
# root, must not have a passphrase, and must not be in the Nix store. The
# builder's SSH host key must be trusted: set `publicHostKey`, or add it to
# root's known_hosts.
#
# The builder side
# ----------------
# Native ARM64 builder, for example an Apple Silicon Mac running Rot or an
# ARM64 server or VM with enough memory for a kernel build. A Mac builds
# under a 16K-page kernel; the results are ordinary aarch64-linux store
# paths. On NixOS the upstream SSH store service is enough:
#
#   services.openssh.enable = true;
#   nix.sshServe = {
#     enable = true;
#     write = true;        # accept build inputs
#     trusted = true;      # nix-ssh may build derivations
#     protocol = "ssh-ng";
#     keys = [ "<the client's SSH public key>" ];
#   };
#
# On another Linux distribution, install Nix, add the build user to
# `trusted-users` in nix.conf and allow it SSH logins with the client's key.
#
# Slow fallback: emulation
# ------------------------
# Without an ARM64 machine, an x86-64 NixOS host can run aarch64-linux
# builds under QEMU user emulation:
#
#   boot.binfmt.emulatedSystems = [ "aarch64-linux" ];
#
# This adds aarch64-linux to the daemon's extra-platforms. It is correct but
# very slow: anything not substituted from a cache, in particular the Asahi
# kernel, can take many hours. Prefer a native builder.
{
  config,
  lib,
  ...
}:
let
  inherit (lib) mkOption types;
  cfg = config.rot.builders.aarch64;
in
{
  options.rot.builders.aarch64 = {
    enable = lib.mkEnableOption "a remote aarch64-linux builder for Rot's Apple Silicon outputs";

    hostName = mkOption {
      type = types.str;
      example = "arm-builder.example.org";
      description = "DNS name or address of the ARM64 Linux build machine.";
    };

    sshUser = mkOption {
      type = types.nullOr types.str;
      default = null;
      example = "nix-ssh";
      description = ''
        User on the builder. It must be a trusted Nix user there
        (`nix.sshServe.trusted = true` makes `nix-ssh` one). `null` uses
        root's SSH configuration.
      '';
    };

    sshKey = mkOption {
      type = types.nullOr types.str;
      default = null;
      example = "/root/.ssh/id_arm_builder";
      description = ''
        Path to the passphrase-less SSH private key used by the Nix daemon
        (root). It must be a file outside the Nix store. `null` uses root's
        SSH configuration.
      '';
    };

    publicHostKey = mkOption {
      type = types.nullOr types.str;
      default = null;
      description = ''
        The builder's SSH host key, base64-encoded
        (`base64 -w0 /etc/ssh/ssh_host_ed25519_key.pub` on the builder).
        `null` relies on root's known_hosts.
      '';
    };

    maxJobs = mkOption {
      type = types.ints.positive;
      default = 1;
      description = "Number of builds sent to the builder at the same time.";
    };

    speedFactor = mkOption {
      type = types.ints.positive;
      default = 1;
      description = "Relative speed, used to choose between several builders.";
    };

    supportedFeatures = mkOption {
      type = types.listOf types.str;
      default = [ "big-parallel" ];
      example = [
        "big-parallel"
        "kvm"
        "nixos-test"
      ];
      description = ''
        System features of the builder. Kernel builds require
        `big-parallel`; add `kvm` and `nixos-test` only if the builder has
        KVM.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = cfg.hostName != "";
        message = "rot.builders.aarch64.hostName must name the build machine.";
      }
      {
        assertion = cfg.sshKey == null || !(lib.hasPrefix builtins.storeDir cfg.sshKey);
        message = "rot.builders.aarch64.sshKey must not point into the Nix store, where every user can read it.";
      }
      {
        assertion = cfg.sshKey == null || lib.hasPrefix "/" cfg.sshKey;
        message = "rot.builders.aarch64.sshKey must be an absolute path.";
      }
    ];

    nix.distributedBuilds = true;
    nix.buildMachines = [
      {
        inherit (cfg)
          hostName
          sshUser
          sshKey
          publicHostKey
          maxJobs
          speedFactor
          supportedFeatures
          ;
        protocol = "ssh-ng";
        systems = [ "aarch64-linux" ];
      }
    ];
    # Let the builder fetch inputs from binary caches instead of receiving
    # them over SSH.
    nix.settings.builders-use-substitutes = true;
  };
}
