# Application group `foreign-packages`: declarative packages from other
# distributions (Arch Linux with the AUR, Debian, Ubuntu, Fedora, openSUSE
# Tumbleweed, Alpine, Void) in one managed Distrobox container per
# distribution and user, exported to the application launcher and to
# ~/.local/bin. See docs/foreign-packages.md.
#
# One generic mechanism, driven by data:
#   - modules/foreign/distros.nix holds every distribution-specific detail
#     (images per architecture, package-manager commands, bootstrap, the
#     kinds and file formats of third-party repositories).
#   - rot.foreign.packages says what to install and rot.foreign.repos from
#     where besides the official repositories. `rot pkg add/remove` and
#     `rot pkg repo add/remove` edit their rot.json part (foreign.packages
#     and foreign.repos, applied by modules/base/settings.nix); lists
#     written in Nix merge with it.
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
  unavailableReason = id: distros.${id}.unavailable or "it has no container image for ${system}";

  # Conservative package names: no spaces, options, paths or version specs.
  validName = name: builtins.match "[A-Za-z0-9@_+][A-Za-z0-9@._+-]{0,127}" name != null;

  # Third-party repositories. A string is a shorthand (ppa:, copr:, obs:);
  # an attribute set names exactly one source. Each entry is normalised to
  # { name, kind, source | url+key, fingerprint, suites, components } and
  # checked here, so the reconciler only sees well-formed data.
  repoKinds = {
    ppa = {
      pattern = "[a-z0-9][a-z0-9.+-]*/[a-z0-9][a-z0-9.+-]*";
      example = "ppa:deadsnakes/ppa";
      distro = "Ubuntu";
    };
    copr = {
      pattern = "@?[A-Za-z0-9_.-]+/[A-Za-z0-9_.+-]+";
      example = "copr:atim/starship";
      distro = "Fedora";
    };
    obs = {
      pattern = "[A-Za-z0-9_.+-]+(:[A-Za-z0-9_.+-]+)*/[A-Za-z0-9_.+-]+";
      example = "obs:home:user:project/openSUSE_Tumbleweed";
      distro = "openSUSE";
    };
  };
  nullStr = types.nullOr types.str;
  repoOption =
    type: default: description:
    mkOption { inherit type default description; };
  repoType = types.coercedTo types.str (s: { shorthand = s; }) (
    types.submodule {
      options = {
        shorthand = mkOption {
          type = nullStr;
          default = null;
          internal = true;
          description = "The string form of the repository, when it was written as one.";
        };
        name =
          repoOption nullStr null
            "Name of the repository (required for url repositories; on Arch Linux its database name).";
        ppa = repoOption nullStr null "Ubuntu PPA, `<owner>/<name>`.";
        copr = repoOption nullStr null "Fedora COPR project, `<owner>/<project>` or `@<group>/<project>`.";
        obs = repoOption nullStr null "openSUSE Build Service repository, `<project>/<repository>`.";
        url =
          repoOption nullStr null
            "Base address of a signed repository (apt URIs, rpm baseurl, pacman Server).";
        key = repoOption nullStr null "HTTPS address of the repository's OpenPGP signing key.";
        fingerprint = repoOption nullStr null "Full fingerprint of the signing key that Rot may trust.";
        suites =
          repoOption (types.listOf types.str) [ ]
            "Debian and Ubuntu: the suites; `{codename}` is the container's release.";
        components = repoOption (types.nullOr (
          types.listOf types.str
        )) null "Debian and Ubuntu: the components (default `[ \"main\" ]`; `[ ]` for a flat repository).";
      };
    }
  );
  sourceKeys = [
    "ppa"
    "copr"
    "obs"
    "url"
  ];
  repoNameRe = "[A-Za-z0-9][A-Za-z0-9._+-]{0,63}";
  normFingerprint = f: if f == null then null else lib.toUpper (lib.replaceStrings [ " " ] [ "" ] f);

  normaliseRepo =
    id: e:
    let
      parsed = if e.shorthand == null then null else builtins.match "(ppa|copr|obs):(.*)" e.shorthand;
      given = lib.filter (k: e.${k} != null) sourceKeys;
      kind =
        if e.shorthand != null then
          (if parsed == null then null else builtins.elemAt parsed 0)
        else if builtins.length given == 1 then
          builtins.head given
        else
          null;
      source =
        if parsed != null then
          builtins.elemAt parsed 1
        else if kind != null && kind != "url" then
          e.${kind}
        else
          null;
      owner = lib.head (lib.splitString "/" source);
      rest = lib.last (lib.splitString "/" source);
      defaultName =
        if source == null then
          null
        else if kind == "ppa" then
          "ppa-${owner}-${rest}"
        else if kind == "copr" then
          "copr-${lib.replaceStrings [ "@" ] [ "group-" ] owner}-${rest}"
        else if kind == "obs" then
          "obs-${lib.replaceStrings [ ":" "/" ] [ "-" "-" ] source}"
        else
          null;
      fingerprint = normFingerprint e.fingerprint;
      label =
        if e.shorthand != null then
          e.shorthand
        else if kind == "url" then
          e.url
        else if kind != null then
          "${kind}:${source}"
        else
          builtins.toJSON (lib.filterAttrs (_: v: v != null && v != [ ]) e);
      apt = (distros.${id}.repos.format or null) == "deb822";
      kinds = distros.${id}.repos.kinds or [ ];
      problems =
        lib.optional (e.shorthand != null && parsed == null)
          "a repository written as a string starts with ppa:, copr: or obs:; describe other repositories with url, key and fingerprint"
        ++ lib.optional (
          e.shorthand == null && builtins.length given != 1
        ) "set exactly one of ${lib.concatStringsSep ", " sourceKeys}"
        ++ lib.optionals (kind != null) (
          lib.optional (!(builtins.elem kind kinds)) (
            if kinds == [ ] then
              "${distros.${id}.name} takes packages from its official repositories only"
            else if kind == "url" then
              "${distros.${id}.name} does not take url repositories"
            else
              "${kind} repositories are for ${repoKinds.${kind}.distro}; ${distros.${id}.name} takes: ${lib.concatStringsSep ", " kinds}"
          )
          ++ lib.optional (
            kind != "url" && builtins.match repoKinds.${kind}.pattern source == null
          ) "${kind} repositories are written ${repoKinds.${kind}.example}"
          ++ lib.optionals (kind == "url") (
            lib.optional (
              builtins.match "https?://[^[:space:]]+" e.url == null
            ) "url must be an http(s) address"
            ++ lib.optional (
              e.key == null || builtins.match "https://[^[:space:]]+" e.key == null
            ) "key must be the https address of the repository's signing key"
            ++ lib.optional (
              fingerprint == null
            ) "fingerprint (of the signing key) is required for url repositories"
            ++ lib.optional (e.name == null) "name is required for url repositories"
            ++ lib.optional (
              apt && e.suites == [ ]
            ) "suites is required for apt repositories, for example [ \"stable\" ] or [ \"{codename}\" ]"
          )
          ++ lib.optional (kind != "url" && e.key != null) "key is only for url repositories"
          ++ lib.optional (
            kind != "url" && (e.suites != [ ] || e.components != null)
          ) "suites and components are only for url repositories"
          ++ lib.optional (
            kind == "url" && !apt && (e.suites != [ ] || e.components != null)
          ) "suites and components are only for Debian and Ubuntu repositories"
        )
        ++ lib.optional (
          fingerprint != null && builtins.match "[0-9A-F]{40}|[0-9A-F]{64}" fingerprint == null
        ) "fingerprint must be the full 40 (or 64) hexadecimal digits of the key"
        ++ lib.optional (
          e.name != null && builtins.match repoNameRe e.name == null
        ) "name may hold letters, digits and . _ + - (64 at most), starting with a letter or digit"
        ++ lib.optional (
          !(lib.all (x: builtins.match "[A-Za-z0-9{}._/-]+" x != null) e.suites)
          || !(lib.all (x: builtins.match "[A-Za-z0-9._-]+" x != null) (lib.defaultTo [ ] e.components))
        ) "suites and components are plain words";
    in
    {
      inherit label problems;
      value = {
        name = if e.name != null then e.name else defaultName;
        inherit kind fingerprint;
      }
      // (
        if kind == "url" then
          {
            inherit (e) url key suites;
            components = if e.components == null then (if apt then [ "main" ] else [ ]) else e.components;
          }
        else
          { inherit source; }
      );
    };

  repoEntries = lib.mapAttrs (id: map (normaliseRepo id)) cfg.repos;
  repoProblems = lib.concatLists (
    lib.mapAttrsToList (
      id: entries:
      lib.concatMap (r: map (p: "- ${id}: ${r.label}: ${p}") r.problems) entries
      ++ (
        let
          values = lib.unique (map (r: r.value) (lib.filter (r: r.problems == [ ]) entries));
          names = map (r: r.name) values;
        in
        map (n: "- ${id}: two different repositories are named ${n}; give one another name") (
          lib.unique (lib.filter (n: lib.count (x: x == n) names > 1) names)
        )
      )
    ) (lib.filterAttrs (id: _: distros ? ${id}) repoEntries)
  );
  reposFor =
    id: lib.sort (a: b: a.name < b.name) (lib.unique (map (r: r.value) (repoEntries.${id} or [ ])));

  configured = lib.filterAttrs (_: l: l != [ ]) cfg.packages;
  configuredRepos = lib.filterAttrs (_: l: l != [ ]) cfg.repos;
  declaredIds = lib.unique (builtins.attrNames configured ++ builtins.attrNames configuredRepos);
  generated = lib.filter (id: available ? ${id}) declaredIds;

  normalUsers = builtins.attrNames (lib.filterAttrs (_: u: u.isNormalUser) config.users.users);
  users = lib.sort lib.lessThan (if cfg.users == null then normalUsers else lib.unique cfg.users);

  # Every distribution; those without an image for this system carry the
  # reason instead, so the tools can say why they are missing.
  distrosJson = builtins.toJSON (
    lib.mapAttrs (
      id: d:
      if available ? ${id} then
        {
          inherit id;
          inherit (d) name commands bootstrap;
          errorPattern = d.errorPattern or null;
          repos = d.repos or { kinds = [ ]; };
          image = d.image.${system};
        }
      else
        {
          inherit id;
          inherit (d) name;
          image = null;
          unavailable = unavailableReason id;
        }
    ) distros
  );

  desiredJson =
    id:
    builtins.toJSON {
      distro = id;
      container = "rot-${id}";
      image = available.${id}.image.${system};
      packages = lib.sort lib.lessThan (lib.unique (cfg.packages.${id} or [ ]));
      repos = reposFor id;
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
      pkgs.diffutils
      pkgs.curl
      pkgs.gnupg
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

    repos = mkOption {
      type = types.attrsOf (types.listOf repoType);
      default = { };
      example = literalExpression ''
        {
          ubuntu = [ "ppa:deadsnakes/ppa" ];
          fedora = [ "copr:atim/starship" ];
          opensuse = [ "obs:home:user:project/openSUSE_Tumbleweed" ];
          debian = [
            {
              name = "vscode";
              url = "https://packages.microsoft.com/repos/code";
              suites = [ "stable" ];
              key = "https://packages.microsoft.com/keys/microsoft.asc";
              fingerprint = "BC528686B50D79E339D3721CEB3E94ADBE1229CF";
            }
          ];
        }
      '';
      description = ''
        Third-party repositories for {option}`rot.foreign.packages`, keyed by
        distribution. Shorthands: `ppa:<owner>/<name>` (Ubuntu),
        `copr:<owner>/<project>` (Fedora; `@group/project` for groups) and
        `obs:<project>/<repository>` (openSUSE). Any other signed
        repository is an attribute set with `name`, `url`, `key` (the
        https address of its signing key) and `fingerprint`, plus `suites`
        and optionally `components` (default `[ "main" ]`) for Debian and
        Ubuntu, where `{codename}` stands for the container's release; for
        Arch Linux `name` is the repository's database name and `url` its
        `Server`. Shorthands take an optional `fingerprint` as well
        (`{ copr = "owner/project"; fingerprint = "…"; }`).

        Rot fetches each signing key over HTTPS, checks its fingerprint (the
        declared one; for a PPA the one Launchpad publishes; otherwise the
        one seen when the repository was added, which may then not change)
        and installs only that key. Repositories Rot did not add are never
        touched. `foreign.repos` in {file}`rot.json` (edited by
        `rot pkg repo add` and `rot pkg repo remove`) is merged into this
        option. Alpine and Void take only their official repositories.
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
          assertion = lib.all (id: distros ? ${id}) (builtins.attrNames cfg.repos);
          message = "rot.foreign.repos (foreign.repos in rot.json, or Nix) names unknown distributions: ${
            lib.concatStringsSep ", " (lib.filter (id: !(distros ? ${id})) (builtins.attrNames cfg.repos))
          }. Known: ${lib.concatStringsSep ", " knownIds}.";
        }
        {
          assertion = lib.all (id: !(distros ? ${id}) || available ? ${id}) declaredIds;
          message = "rot.foreign declares packages or repositories for distributions not available on ${system}:\n${
            lib.concatMapStringsSep "\n" (id: "- ${id}: ${unavailableReason id}") (
              lib.filter (id: distros ? ${id} && !(available ? ${id})) declaredIds
            )
          }\nAvailable here: ${lib.concatStringsSep ", " (builtins.attrNames available)}.";
        }
        {
          assertion = repoProblems == [ ];
          message = "rot.foreign.repos (foreign.repos in rot.json, or Nix) has invalid repositories:\n${lib.concatStringsSep "\n" repoProblems}";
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
          assertion = declaredIds == [ ] || enabled;
          message = "rot.foreign declares packages or repositories for ${lib.concatStringsSep ", " declaredIds}, but the foreign-packages group is off. Run `rot group enable foreign-packages` (or set rot.groups.foreign-packages.enable = true).";
        }
        {
          assertion = cfg.users == null || lib.all (u: config.users.users ? ${u}) cfg.users;
          message = "rot.foreign.users names users that do not exist: ${
            lib.concatStringsSep ", " (
              lib.filter (u: !(config.users.users ? ${u})) (if cfg.users == null then [ ] else cfg.users)
            )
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
      // lib.listToAttrs (
        map (
          id:
          lib.nameValuePair "rot/foreign/${id}.json" {
            text = desiredJson id;
            mode = "0444";
          }
        ) generated
      );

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
