# Application group `foreign-packages`: declarative packages from other
# distributions (Arch Linux with the AUR, Debian, Ubuntu, Fedora, openSUSE
# Tumbleweed, Alpine, Void) in one managed Distrobox container per
# distribution and user, exported to the application launcher and to
# ~/.local/bin. See docs/foreign-packages.md.
#
# One generic mechanism, driven by data:
#   - modules/foreign/distros.nix holds every distribution-specific detail
#     (images per architecture, package-manager commands, bootstrap).
#   - rot.foreign.packages says what to install. `rot pkg add/remove` edit
#     its rot.json part (foreign.packages.<distro>, applied by
#     modules/base/settings.nix); lists written in Nix merge with it.
#   - /etc/rot/foreign/distros.json and /etc/rot/foreign/<distro>.json carry
#     both to the reconciler `rot-foreign-sync`, which runs as each user.
#
# Units, all in the user manager and never on the login path:
#   - rot-foreign.target is wanted by default.target with
#     DefaultDependencies=no, so default.target is not ordered after it and
#     nothing in the session waits for a synchronisation.
#   - It wants rot-foreign@<distro>.path and rot-foreign@<distro>.service for
#     every distribution available on this system. Instances for
#     distributions without packages return at once; keeping them means
#     that packages from a distribution whose list was emptied or dropped
#     are still removed.
#   - The .path instance watches /etc/rot/foreign/<distro>.json. The file is
#     copied (mode 0444), not linked, so each activation replaces it and the
#     watch fires; a symlink into the store would never change.
#   - Activation also starts rot-foreign.target (without waiting) for users
#     who are logged in, so a switch takes effect immediately.
#   - The service is an idle-priority oneshot; image downloads and package
#     transactions happen in the background. Its quiet mode returns at once
#     when nothing changed, so a normal login starts no container.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib)
    mkOption
    types
    literalExpression
    ;

  enabled = config.rot.groups.foreign-packages.enable;
  cfg = config.rot.foreign;
  system = pkgs.stdenv.hostPlatform.system;

  distros = import ../foreign/distros.nix;
  available = lib.filterAttrs (_: d: (d.image.${system} or null) != null) distros;
  knownIds = builtins.attrNames distros;

  # Conservative package names: no spaces, options, paths or version specs.
  validName = name: builtins.match "[A-Za-z0-9@_+][A-Za-z0-9@._+-]{0,127}" name != null;

  configured = lib.filterAttrs (_: l: l != [ ]) cfg.packages;
  generated = lib.filterAttrs (id: _: available ? ${id}) configured;

  normalUsers = builtins.attrNames (
    lib.filterAttrs (_: u: u.isNormalUser) config.users.users
  );
  users = lib.sort lib.lessThan (if cfg.users == null then normalUsers else lib.unique cfg.users);

  distrosJson = builtins.toJSON (
    lib.mapAttrs (id: d: {
      inherit id;
      inherit (d) name commands bootstrap;
      image = d.image.${system};
    }) available
  );

  desiredJson =
    id: packages:
    builtins.toJSON {
      distro = id;
      container = "rot-${id}";
      image = available.${id}.image.${system};
      packages = lib.sort lib.lessThan (lib.unique packages);
      inherit users;
    };

  sync = pkgs.writeShellApplication {
    name = "rot-foreign-sync";
    # Distrobox itself is called through /run/current-system/sw/bin (see the
    # script); it is installed below. Podman is the NixOS-wrapped package,
    # which finds the setuid newuidmap/newgidmap in /run/wrappers.
    runtimeInputs = [
      config.virtualisation.podman.package
      pkgs.jq
      pkgs.coreutils
      pkgs.findutils
      pkgs.gnugrep
      pkgs.gnused
      pkgs.gawk
      pkgs.util-linux
      pkgs.getent
    ];
    text = builtins.readFile ../foreign/rot-foreign-sync.sh;
    meta = {
      description = "Reconcile Rot-managed Distrobox containers with rot.foreign.packages";
      mainProgram = "rot-foreign-sync";
      platforms = lib.platforms.linux;
    };
  };

  instances = map (id: "rot-foreign@${id}") (builtins.attrNames available);
in
{
  options.rot.foreign = {
    packages = mkOption {
      type = types.attrsOf (types.listOf types.str);
      default = { };
      example = literalExpression ''
        {
          arch = [ "spotify" "visual-studio-code-bin" ];
          debian = [ "htop" ];
        }
      '';
      description = ''
        Packages to install from other distributions, keyed by distribution
        (${lib.concatStringsSep ", " knownIds}). Each distribution gets one
        Distrobox container per user, `rot-<distro>`; desktop entries and
        commands of the listed packages are exported to the application
        launcher and to {file}`~/.local/bin`. Arch Linux names may be AUR
        packages.

        `foreign.packages` in the host flake's {file}`rot.json` (edited by
        `rot pkg add` and `rot pkg remove`) is merged into this option.
        Removing a package from both removes it from the container;
        packages installed by hand inside a container are never touched.
        Requires `rot.groups.foreign-packages.enable`.
      '';
    };

    users = mkOption {
      type = types.nullOr (types.listOf types.str);
      default = null;
      example = [ "alice" ];
      description = ''
        Users who get the foreign packages. `null` means every user with
        `isNormalUser = true`.
      '';
    };
  };

  config = lib.mkMerge [
    {
      assertions = [
        {
          assertion = lib.all (id: distros ? ${id}) (builtins.attrNames cfg.packages);
          message = "rot.foreign.packages (foreign.packages in rot.json, or Nix) names unknown distributions: ${
            lib.concatStringsSep ", " (lib.filter (id: !(distros ? ${id})) (builtins.attrNames cfg.packages))
          }. Known: ${lib.concatStringsSep ", " knownIds}.";
        }
        {
          assertion = lib.all (id: !(distros ? ${id}) || available ? ${id}) (builtins.attrNames configured);
          message = "rot.foreign.packages lists packages for ${
            lib.concatStringsSep ", " (
              lib.filter (id: distros ? ${id} && !(available ? ${id})) (builtins.attrNames configured)
            )
          }, which publishes no official image for ${system}. Available here: ${
            lib.concatStringsSep ", " (builtins.attrNames available)
          }.";
        }
        {
          assertion = lib.all validName (lib.concatLists (builtins.attrValues cfg.packages));
          message = "rot.foreign.packages contains invalid package names: ${
            lib.concatMapStringsSep ", " builtins.toJSON (
              lib.filter (n: !(validName n)) (lib.concatLists (builtins.attrValues cfg.packages))
            )
          }. Use plain package names (letters, digits and @ . _ + -, not starting with - or .).";
        }
        {
          assertion = configured == { } || enabled;
          message = "rot.foreign.packages lists packages for ${lib.concatStringsSep ", " (builtins.attrNames configured)}, but the foreign-packages group is off. Run `rot group enable foreign-packages` (or set rot.groups.foreign-packages.enable = true).";
        }
        {
          assertion = cfg.users == null || lib.all (u: config.users.users ? ${u}) cfg.users;
          message = "rot.foreign.users names users that do not exist: ${
            lib.concatStringsSep ", " (lib.filter (u: !(config.users.users ? ${u})) (if cfg.users == null then [ ] else cfg.users))
          }.";
        }
        {
          assertion = !enabled || config.virtualisation.podman.enable;
          message = "rot.groups.foreign-packages runs its containers with rootless Podman; virtualisation.podman.enable must not be false.";
        }
      ];
    }

    (lib.mkIf enabled {
      # Rootless Podman. Plain defaults so that the containers group (which
      # sets the same values) and explicit user settings both win cleanly.
      virtualisation.podman.enable = lib.mkDefault true;

      environment.systemPackages = [
        pkgs.distrobox
        sync
      ];

      # Exported commands are appended to PATH, after every system
      # directory, so they never shadow a host command. NixOS adds
      # ~/.local/bin only with environment.localBinInPath (default off,
      # and it prepends).
      environment.extraInit = ''
        case ":$PATH:" in
          *":$HOME/.local/bin:"*) ;;
          *) export PATH="$PATH:$HOME/.local/bin" ;;
        esac
      '';

      environment.etc = {
        "rot/foreign/distros.json".text = distrosJson;
      }
      // lib.mapAttrs' (
        id: packages:
        lib.nameValuePair "rot/foreign/${id}.json" {
          text = desiredJson id packages;
          mode = "0444";
        }
      ) generated;

      systemd.user.services."rot-foreign@" = {
        description = "Rot: synchronise packages from %i";
        after = [ "graphical-session.target" ];
        # Not for root or system accounts; the target pulls this in for
        # every user manager.
        unitConfig.ConditionUser = "!@system";
        serviceConfig = {
          Type = "oneshot";
          ExecStart = "${lib.getExe sync} --quiet %i";
          Nice = 19;
          IOSchedulingClass = "idle";
          # Bounded, but generous enough for a first image download plus an
          # AUR build.
          TimeoutStartSec = "3h";
        };
      };

      systemd.user.paths."rot-foreign@" = {
        description = "Rot: watch the %i package list";
        unitConfig.ConditionUser = "!@system";
        pathConfig.PathChanged = "/etc/rot/foreign/%i.json";
      };

      systemd.user.targets.rot-foreign = {
        description = "Rot: packages from other distributions";
        wantedBy = [ "default.target" ];
        wants = map (i: "${i}.path") instances ++ map (i: "${i}.service") instances;
        unitConfig.DefaultDependencies = false;
      };

      system.userActivationScripts.rot-foreign = ''
        ${config.systemd.package}/bin/systemctl --user start --no-block rot-foreign.target || true
      '';
    })
  ];
}
