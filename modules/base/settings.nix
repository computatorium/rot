# Structured host settings: rot.json.
#
# The host flake's rot.json holds the explicit Rot choices made in the
# installer and with `rot set`, `rot group` and `rot pkg`. Its JSON tree
# mirrors the `rot` option tree for a fixed set of options:
#
#   {
#     "desktop": "sway",
#     "appearance": { "theme": "rot", "palette": "rot-minimal", "accent": "palette", "mode": "dark" },
#     "boot": { "splash": true },
#     "hardware": { "machine": "apple-j293", "nvidia": "none", "laptop": true },
#     "groups": { "office": { "enable": true } },
#     "foreign": { "packages": { "arch": [ "spotify" ] }, "repos": { "ubuntu": [ "ppa:o/n" ] } },
#     "packages": [ "ripgrep", "kdePackages.kate" ]
#   }
#
# `packages` (edited by `rot install` and `rot remove`) holds Nixpkgs
# attribute names and is added to environment.systemPackages; a name that
# is not a package of this system's Nixpkgs fails an assertion naming it.
#
# Only explicit choices are stored; everything absent keeps its default.
# Each present key becomes one ordinary definition at normal priority, so
# rot.json and .nix files combine like any two NixOS modules: a value set
# in both conflicts (lists such as foreign.packages.<distro> are merged).
# Keep each choice in one place, rot.json for these keys, .nix files for
# everything else.
#
# Every key has its own `lib.mkIf`, so the attribute structure of the
# definitions below is static. Defining `config.rot` from the file's
# contents as a whole would make the set of defined options depend on
# rot.host.source, itself an option under `config.rot`, and evaluation
# would recurse. Unknown keys and values of the wrong type are not applied;
# they fail one assertion that names them, instead of a raw type error.
#
# rot.json is plain source read with builtins.readFile/fromJSON (no import
# from derivation). In a Git host flake it must be tracked (`git add rot.json`).
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib) mkOption types;

  catalog = import ../../catalog.nix;
  cfg = config.rot;
  file = cfg.settingsFile;

  exists = file != null && builtins.pathExists file;
  # An empty (or whitespace-only) file is an empty object, as for `rot`.
  text = if exists then builtins.readFile file else "";
  raw = if builtins.match "[[:space:]]*" text != null then { } else builtins.fromJSON text;
  settings = if builtins.isAttrs raw then raw else { };

  showValues = values: lib.concatMapStringsSep ", " builtins.toJSON values;
  oneOf = values: {
    check = v: builtins.elem v values;
    expect = "one of ${showValues values}";
  };
  bool = {
    check = builtins.isBool;
    expect = "true or false";
  };
  attrName = "[A-Za-z0-9_][A-Za-z0-9_'+-]*";
  isAttrPath = p: builtins.isString p && builtins.match "${attrName}([.]${attrName})*" p != null;

  # The whitelist: dotted key -> how to check its value. The key is also
  # the option path under `rot`.
  leaves = {
    desktop = oneOf (builtins.attrNames catalog.desktops);
    "appearance.theme" = oneOf (builtins.attrNames catalog.themes);
    "appearance.palette" = {
      check = builtins.isString;
      expect = ''a palette id, for example "rot-minimal" (`rot theme list`)'';
    };
    "appearance.accent" = {
      check = builtins.isString;
      expect = ''"palette", an accent name such as "blue", or a "#rrggbb" colour'';
    };
    "appearance.mode" = oneOf [
      "dark"
      "light"
    ];
    "boot.splash" = bool;
    "hardware.machine" = oneOf ([ null ] ++ builtins.attrNames catalog.machines);
    "hardware.nvidia" = oneOf [
      "none"
      "open"
      "proprietary"
    ];
    "hardware.laptop" = bool;
    "foreign.packages" = {
      check =
        v:
        builtins.isAttrs v
        && lib.all (l: builtins.isList l && lib.all builtins.isString l) (builtins.attrValues v);
      expect = ''an object of package-name lists, for example { "arch": [ "spotify" ] }'';
    };
    "foreign.repos" = {
      check =
        v:
        builtins.isAttrs v
        && lib.all (
          l: builtins.isList l && lib.all (r: builtins.isString r || builtins.isAttrs r) l
        ) (builtins.attrValues v);
      expect = ''an object of repository lists, for example { "ubuntu": [ "ppa:owner/name" ] }'';
    };
    packages = {
      check = v: builtins.isList v && lib.all isAttrPath v;
      expect = ''a list of Nixpkgs attribute names, for example [ "ripgrep", "kdePackages.kate" ]'';
    };
  }
  // lib.mapAttrs' (id: _: lib.nameValuePair "groups.${id}.enable" bool) catalog.groups;

  leafNames = builtins.attrNames leaves;
  allowed = "desktop, appearance.theme, appearance.palette, appearance.accent, appearance.mode, boot.splash, hardware.machine, hardware.nvidia, hardware.laptop, groups.<id>.enable (id: ${lib.concatStringsSep ", " (builtins.attrNames catalog.groups)}), foreign.packages.<distro>, foreign.repos.<distro>, packages";

  pathOf = lib.splitString ".";
  present = name: lib.hasAttrByPath (pathOf name) settings;
  get = name: lib.getAttrFromPath (pathOf name) settings;
  valid = name: present name && leaves.${name}.check (get name);
  setting = name: lib.mkIf (valid name) (get name);

  isPrefix = name: lib.any (l: lib.hasPrefix "${name}." l) leafNames;

  # Keys that are neither a whitelisted leaf nor an object on the way to one.
  structural =
    prefix: value:
    lib.concatLists (
      lib.mapAttrsToList (
        k: v:
        let
          name = if prefix == "" then k else "${prefix}.${k}";
        in
        if lib.hasInfix "." k then
          [ "- ${builtins.toJSON k}: not a Rot setting; nest the keys as JSON objects" ]
        else if leaves ? ${name} then
          [ ]
        else if isPrefix name then
          if builtins.isAttrs v then structural name v else [ "- ${name}: must be a JSON object" ]
        else
          [ "- ${name}: not a Rot setting" ]
      ) value
    );

  invalid = map (
    name: "- ${name} = ${builtins.toJSON (get name)}: expected ${leaves.${name}.expect}"
  ) (lib.filter (name: present name && !valid name) leafNames);

  problems = structural "" settings ++ invalid;

  resolve =
    name:
    let
      found = builtins.tryEval (
        let
          v = lib.attrByPath (pathOf name) null pkgs;
        in
        if lib.isDerivation v then v else null
      );
    in
    if found.success then found.value else null;
  packageNames = if valid "packages" then get "packages" else [ ];
  unknownPackages = lib.filter (name: resolve name == null) packageNames;
in
{
  options.rot.settingsFile = mkOption {
    type = types.nullOr types.path;
    default =
      if cfg.host.source != null && builtins.pathExists "${cfg.host.source}/rot.json" then
        "${cfg.host.source}/rot.json"
      else
        null;
    defaultText = lib.literalMD ''
      `"''${config.rot.host.source}/rot.json"` when `rot.host.source` is set
      and the host flake contains rot.json, otherwise `null`
    '';
    example = lib.literalExpression "./rot.json";
    description = ''
      Structured settings file (rot.json) with explicit Rot choices, edited
      by `rot set`, `rot group` and `rot pkg`. Its keys mirror options under
      `rot`: `desktop`, `appearance.theme`, `appearance.palette`,
      `appearance.accent`, `appearance.mode`,
      `boot.splash`, `hardware.machine`, `hardware.nvidia`,
      `hardware.laptop`, `groups.<id>.enable` and
      `foreign.packages.<distro>`, `foreign.repos.<distro>`. Each present key is an ordinary
      definition of that option, so setting the same option in a .nix file
      as well is a conflict. `packages`, written by `rot install`, lists
      Nixpkgs attribute names added to `environment.systemPackages`.
      `null` reads no file.
    '';
  };

  config = {
    assertions = [
      {
        assertion = file == null || exists;
        message = "rot.settingsFile = ${toString file} does not exist.";
      }
      {
        assertion = builtins.isAttrs raw;
        message = "${toString file} must contain one JSON object, for example { \"desktop\": \"sway\" }.";
      }
      {
        assertion = problems == [ ];
        message = ''
          ${toString file} has settings Rot does not apply:
          ${lib.concatStringsSep "\n" problems}
          Allowed keys: ${allowed}.
          Fix it with `rot unset`, `rot group reset` or `rot edit rot`.
        '';
      }
      {
        assertion = unknownPackages == [ ];
        message = ''
          ${toString file} lists names that are not packages in this system's Nixpkgs: ${lib.concatStringsSep ", " unknownPackages}.
          `rot search <term>` finds the attribute name; `rot remove <name>` removes an entry.
        '';
      }
    ];

    environment.systemPackages = lib.mkIf (packageNames != [ ]) (
      lib.filter (p: p != null) (map resolve packageNames)
    );

    rot = {
      desktop = setting "desktop";
      appearance = {
        theme = setting "appearance.theme";
        palette = setting "appearance.palette";
        accent = setting "appearance.accent";
        mode = setting "appearance.mode";
      };
      boot.splash = setting "boot.splash";
      hardware = {
        machine = setting "hardware.machine";
        nvidia = setting "hardware.nvidia";
        laptop = setting "hardware.laptop";
      };
      groups = lib.mapAttrs (id: _: { enable = setting "groups.${id}.enable"; }) catalog.groups;
      foreign.packages = setting "foreign.packages";
      foreign.repos = setting "foreign.repos";
    };
  };
}
