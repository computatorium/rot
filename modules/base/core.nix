# Foundation of every Rot installation: networking, time, memory pressure,
# administrator access, an editor, diagnostics and offline help. Mostly
# upstream defaults, restated with mkDefault so they stay visible. Nothing
# orders a login after network-online.target.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;

  # Rot's docs, offline at /run/current-system/sw/share/doc/rot.
  rotDocs = pkgs.runCommand "rot-docs-${cfg.release.version or "unknown"}" { } ''
    mkdir -p "$out/share/doc/rot"
    cp -R --no-preserve=mode ${../../docs}/. "$out/share/doc/rot/"
  '';

  # Members of `wheel`, however they were declared.
  wheelMembers =
    lib.attrNames (
      lib.filterAttrs (_: u: u.group == "wheel" || builtins.elem "wheel" u.extraGroups) config.users.users
    )
    ++ (config.users.groups.wheel.members or [ ]);

  hasAdministrator = lib.any (
    name: name != "root" && (config.users.users.${name}.isNormalUser or false)
  ) wheelMembers;
in
{
  config = lib.mkMerge [
    {
      networking.networkmanager.enable = lib.mkDefault true;
      networking.firewall.enable = lib.mkDefault true;

      services.timesyncd.enable = lib.mkDefault true;

      # zram swap and systemd-oomd on the root and user slices (Fedora's
      # defaults): stop the offending cgroup before the desktop stalls.
      zramSwap.enable = lib.mkDefault true;
      systemd.oomd = {
        enableRootSlice = lib.mkDefault true;
        enableUserSlices = lib.mkDefault true;
      };

      services.journald.settings.Journal.SystemMaxUse = lib.mkDefault "1G";

      # /tmp stays on disk: large builds would not fit in RAM.
      boot.tmp.cleanOnBoot = lib.mkDefault true;

      security.sudo.enable = lib.mkDefault true;
      security.sudo.wheelNeedsPassword = lib.mkDefault true;

      # The default EDITOR; `rot edit` honours VISUAL and EDITOR.
      programs.nano.enable = lib.mkDefault true;

      documentation = {
        enable = lib.mkDefault true;
        man.enable = lib.mkDefault true;
        doc.enable = lib.mkDefault true;
        nixos.enable = lib.mkDefault true;
      };

      # Needs a channel's programs.sqlite, which flake systems lack.
      programs.command-not-found.enable = lib.mkDefault false;

      environment.systemPackages = [
        rotDocs
        pkgs.man-pages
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

    # With zram as the only swap, swapping is cheap (kernel docs: swappiness
    # above 100 for in-memory swap, no read-ahead clusters).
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
