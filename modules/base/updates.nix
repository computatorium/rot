# Automatic updates (docs/updating.md). rot-update.timer runs
# `rot update --auto` daily or weekly. It skips while updates are off,
# backing off after a failure, busy, with unbuilt edits in /etc/nixos, on
# low battery, on a metered connection or with little free space; otherwise
# it updates the Rot input, builds, and makes the result the next boot's
# default (never switching the running system), then notifies logged-in
# users. It runs at idle priority and is the first killed under memory
# pressure.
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
