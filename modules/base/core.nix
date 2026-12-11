# Required foundation of every Rot installation, console-only included:
# networking, name resolution and certificates, administrator access, a
# text editor, basic diagnostics, local help, memory pressure handling and
# time synchronisation. Desktop profiles add the graphical session on top.
#
# Most of this is upstream NixOS default behaviour; it is spelled out here
# (with mkDefault where Rot chooses a value) so that the foundation is
# visible in one place and cannot silently disappear.
#
# Network readiness and login
# ---------------------------
# Local login never waits for the network. At this Nixpkgs revision:
#   - NetworkManager.service is wanted by multi-user.target and is not
#     ordered before getty, greetd or display managers;
#   - NetworkManager-wait-online.service is only `wantedBy =
#     [ "network-online.target" ]` (services/networking/networkmanager.nix);
#   - network-online.target is a passive upstream target that NixOS does
#     not pull into multi-user.target. It is started only when a real
#     consumer wants it: remote file systems (`_netdev`/NFS/CIFS mounts get
#     Wants/After=network-online.target from systemd-fstab-generator),
#     services that declare `wants`/`after` on it, and timer-activated jobs
#     such as fwupd-refresh;
#   - systemd-user-sessions.service (which gates logins) is ordered after
#     network.target and remote-fs.target, not after network-online.target.
# Rot therefore adds no `wants` on network-online.target anywhere, keeps
# NetworkManager-wait-online enabled for those real consumers, and never
# orders a login manager or user session after it. A host with a remote
# home directory still waits for it, which is correct.
#
# Name resolution and certificates
# --------------------------------
# NetworkManager with its default DNS handling (`networking.networkmanager.dns
# = "default"`) writes /etc/resolv.conf through resolvconf; certificate
# trust is the upstream Mozilla bundle from `security.pki` (cacert),
# installed as /etc/ssl/certs/ca-certificates.crt and used by Nix/Lix
# (CURL_CA_BUNDLE in the daemon), NetworkManager and applications. Neither
# is changed by Rot; hosts may enable services.resolved or add
# `security.pki.certificateFiles` in ordinary configuration.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;

  # Rot's operating instructions, readable offline as
  # /run/current-system/sw/share/doc/rot (documentation.doc.enable links
  # /share/doc into the system path).
  rotDocs = pkgs.runCommand "rot-docs-${cfg.release.version or "unknown"}" { } ''
    mkdir -p "$out/share/doc/rot"
    cp -R --no-preserve=mode ${../../docs}/. "$out/share/doc/rot/"
  '';

  # Members of `wheel`, however they were declared.
  wheelMembers =
    lib.attrNames (
      lib.filterAttrs (
        _: u: u.group == "wheel" || builtins.elem "wheel" u.extraGroups
      ) config.users.users
    )
    ++ (config.users.groups.wheel.members or [ ]);

  hasAdministrator =
    lib.any (name: name != "root" && (config.users.users.${name}.isNormalUser or false)) wheelMembers;
in
{
  config = lib.mkMerge [
    {
      # Networking. The installer adds the administrator to the
      # `networkmanager` group so that connections can be managed without
      # sudo. nmcli/nmtui come with NetworkManager.
      networking.networkmanager.enable = lib.mkDefault true;
      networking.firewall.enable = lib.mkDefault true;

      # Time.
      services.timesyncd.enable = lib.mkDefault true;

      # Memory pressure: compressed RAM swap (zstd, up to half of RAM), no
      # swap partition needed, plus systemd-oomd on the root and user
      # slices (Fedora's defaults): under sustained memory pressure or with
      # swap almost full it stops the offending cgroup instead of letting
      # the whole desktop stall until the kernel OOM killer acts.
      zramSwap.enable = lib.mkDefault true;
      systemd.oomd = {
        enableRootSlice = lib.mkDefault true;
        enableUserSlices = lib.mkDefault true;
      };

      # Bounded logs: journald's own cap is 10% of the file system up to
      # 4 GiB; 1 GiB keeps weeks of logs on a desktop.
      services.journald.settings.Journal.SystemMaxUse = lib.mkDefault "1G";

      # /tmp stays on disk (large Nix builds use it, so a RAM-backed /tmp
      # would fail on small machines) and is emptied at each boot.
      boot.tmp.cleanOnBoot = lib.mkDefault true;

      # Administrator access: members of `wheel` use sudo with their own
      # password (upstream defaults, restated so they are not lost).
      security.sudo.enable = lib.mkDefault true;
      security.sudo.wheelNeedsPassword = lib.mkDefault true;

      # Editor: nano, which upstream enables by default and makes the
      # default EDITOR with `lib.mkDefault "nano"` (programs/nano.nix,
      # `programs.nano.defaultEditor`). Set `environment.variables.EDITOR`
      # or another `programs.<editor>.defaultEditor` to change it; `rot edit`
      # honours VISUAL and EDITOR.
      programs.nano.enable = lib.mkDefault true;

      # Local help: man pages, info, package docs and the NixOS manual
      # (`nixos-help`) are upstream defaults; the man index cache stays off
      # so that rebuilds do not regenerate it (`man -k` then falls back to a
      # scan).
      documentation = {
        enable = lib.mkDefault true;
        man.enable = lib.mkDefault true;
        doc.enable = lib.mkDefault true;
        nixos.enable = lib.mkDefault true;
      };

      # Small shell startup. command-not-found needs a channel's
      # programs.sqlite, which flake systems do not have; keep it off rather
      # than printing errors (upstream already defaults to off without the
      # database). Bash completion stays on (upstream default) and loads
      # completions lazily.
      programs.command-not-found.enable = lib.mkDefault false;

      environment.systemPackages = [
        rotDocs
        pkgs.man-pages

        # Diagnostics. iproute2, iputils (ping) and `host` are already
        # installed by NixOS networking; curl, procps, strace and rsync come
        # with the default system path.
        pkgs.pciutils
        pkgs.usbutils
        pkgs.lsof
        pkgs.htop
        pkgs.dnsutils # dig, nslookup
        pkgs.ethtool
        pkgs.file
        pkgs.tree
        pkgs.lm_sensors
      ];
    }

    # Swap that lives in RAM is cheap to use, so prefer compressing idle
    # anonymous memory over dropping file cache (kernel documentation:
    # swappiness above 100 for in-memory swap), and read swapped pages back
    # one at a time instead of in clusters meant for disks. Only when zram is
    # the sole swap; a disk swap device keeps the kernel's defaults.
    (lib.mkIf (config.zramSwap.enable && config.swapDevices == [ ]) {
      boot.kernel.sysctl = {
        "vm.swappiness" = lib.mkDefault 180;
        "vm.page-cluster" = lib.mkDefault 0;
      };
    })

    (lib.mkIf (!cfg.installer.enable && !cfg.installer.firstBoot) {
      warnings = lib.optional (!hasAdministrator) ''
        No normal user is a member of `wheel`. Rot expects at least one
        administrator who can use sudo to change the configuration; add
        `extraGroups = [ "wheel" ]` to a user in configuration.nix.
      '';
    })
  ];
}
