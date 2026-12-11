# Automatic updates.
#
# rot-update.timer starts rot-update.service daily or weekly (randomised by
# up to an hour, caught up after the machine was off). The service runs
# `rot update --auto` as root, which:
#
#   - does nothing when /etc/rot/updates.json says automatic updates are
#     off, while a backoff after failures runs, while another `rot`
#     operation holds /run/lock/rot.lock, while /etc/nixos has edits that
#     are not built yet, on battery below `minBattery` percent, on a
#     connection NetworkManager reports as metered, or with less than
#     `minFreeSpace` GiB free in /nix;
#   - otherwise updates the Rot input of the host flake (exactly what
#     `rot update` does: Nixpkgs follows it, other inputs stay), builds the
#     system and makes it the default for the next boot. It never switches
#     the running system. A new boot entry that does not reach
#     boot-complete.target falls back to the previous one (boot counting,
#     modules/base/boot.nix);
#   - tells logged-in users "Rot <version> is ready" with the release's
#     changelog headline, through their session's own notification server;
#   - records the outcome in /var/lib/rot-update/state.json, which
#     `rot status` and `rot doctor` show. After a failure the next attempt
#     waits 1, 2, 4, then 7 days.
#
# The service starts after the boot has reached its default target, in the
# background: SCHED_IDLE CPU and idle I/O priority, low cgroup weights, and
# the kernel kills it first under memory pressure. As root, Nix builds in
# the service's own processes, so the build inherits all of this while
# builds started by users through the daemon keep the daemon's priority.
#
# /etc/rot/updates.json and <generation>/rot/updates.json hold the
# settings below for the `rot` command.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib) mkOption types;
  cfg = config.rot.updates;

  updatesJson = pkgs.writeText "rot-updates.json" (
    builtins.toJSON {
      inherit (cfg)
        automatic
        schedule
        minBattery
        minFreeSpace
        notify
        ;
    }
  );
in
{
  options.rot.updates = {
    automatic = mkOption {
      type = types.bool;
      default = true;
      example = false;
      description = ''
        Download, build and stage new Rot releases in the background
        (`rot update --auto` from rot-update.timer). A ready update is used
        from the next boot; the running system is never switched. Also set
        by `updates.automatic` in rot.json (`rot set updates on|off`).
      '';
    };

    schedule = mkOption {
      type = types.enum [
        "daily"
        "weekly"
      ];
      default = "daily";
      description = ''
        How often automatic updates check for a new release. Also set by
        `updates.schedule` in rot.json (`rot set update-schedule weekly`).
      '';
    };

    minBattery = mkOption {
      type = types.ints.between 0 100;
      default = 50;
      example = 100;
      description = ''
        On battery power, automatic updates run only while every battery is
        charged to at least this percentage. `100` waits for mains power;
        `0` ignores the battery.
      '';
    };

    minFreeSpace = mkOption {
      type = types.ints.positive;
      default = 5;
      description = ''
        Free space, in GiB, that /nix must have for an automatic update to
        start. `rot clean` frees space.
      '';
    };

    notify = mkOption {
      type = types.bool;
      default = true;
      description = ''
        Show a desktop notification to logged-in users when an automatic
        update is ready (and when automatic updates keep failing).
      '';
    };
  };

  config = lib.mkIf (!config.rot.installer.enable) (
    lib.mkMerge [
      {
        environment.etc."rot/updates.json".source = updatesJson;
        system.systemBuilderCommands = ''
          mkdir -p "$out/rot"
          ln -s ${updatesJson} "$out/rot/updates.json"
        '';
      }

      (lib.mkIf cfg.automatic {
        systemd.timers.rot-update = {
          description = "Automatic Rot updates";
          wantedBy = [ "timers.target" ];
          timerConfig = {
            OnCalendar = cfg.schedule;
            RandomizedDelaySec = "1h";
            Persistent = true;
          };
        };

        systemd.services.rot-update = {
          description = "Automatic Rot update";
          wants = [ "network-online.target" ];
          # A run caught up at boot waits until the boot is finished.
          after = [
            "network-online.target"
            "multi-user.target"
            "graphical.target"
          ];
          environment = {
            HOME = "/var/lib/rot-update";
            XDG_STATE_HOME = "/var/lib/rot-update";
            XDG_CACHE_HOME = "/var/cache/rot-update";
          };
          serviceConfig = {
            Type = "oneshot";
            ExecStart = "${lib.getExe config.rot.packages.rot} update --auto";
            StateDirectory = "rot-update";
            CacheDirectory = "rot-update";
            CPUSchedulingPolicy = "idle";
            IOSchedulingClass = "idle";
            CPUWeight = 20;
            IOWeight = 20;
            OOMScoreAdjust = 500;
            TimeoutStartSec = "6h";
          };
        };
      })
    ]
  );
}
