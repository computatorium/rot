# rot.json: the host's explicit Rot choices (docs/architecture.md). Each
# present key is one ordinary definition of the option of the same path
# under `rot`, behind its own static mkIf so the definitions never depend on
# rot.host.source (which would recurse); `packages` lists Nixpkgs attribute
# paths for environment.systemPackages. Unknown keys and wrong values fail
# one assertion that names them.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib) mkOption types;

  catalog = import ../../catalog.nix;
  fontCatalog = import ../../themes/fonts.nix;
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
    "appearance.fonts.size" = {
      check = v: builtins.isInt v && v >= fontCatalog.sizes.min && v <= fontCatalog.sizes.max;
      expect = "a whole number of points from ${toString fontCatalog.sizes.min} to ${toString fontCatalog.sizes.max}";
    };
    "appearance.fonts.coverage" = oneOf [
      "auto"
      "basic"
      "full"
    ];
    "boot.splash" = bool;
    "hardware.machine" = oneOf ([ null ] ++ builtins.attrNames catalog.machines);
    "hardware.nvidia" = oneOf [
      "none"
      "open"
      "proprietary"
    ];
    "hardware.laptop" = bool;
    "updates.automatic" = bool;
    "updates.schedule" = oneOf [
      "daily"
      "weekly"
    ];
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
        && lib.all (l: builtins.isList l && lib.all (r: builtins.isString r || builtins.isAttrs r) l) (
          builtins.attrValues v
        );
      expect = ''an object of repository lists, for example { "ubuntu": [ "ppa:owner/name" ] }'';
    };
    packages = {
      check = v: builtins.isList v && lib.all isAttrPath v;
      expect = ''a list of Nixpkgs attribute names, for example [ "ripgrep", "kdePackages.kate" ]'';
    };
  }
  // lib.mapAttrs' (id: _: lib.nameValuePair "groups.${id}.enable" bool) catalog.groups
  // lib.genAttrs' fontCategories (
    c:
    lib.nameValuePair "appearance.fonts.${c}" (
      oneOf (builtins.attrNames (lib.filterAttrs (_: f: f.category == c) fontCatalog.fonts))
    )
  );
  fontCategories = [
    "ui"
    "monospace"
    "serif"
    "emoji"
  ];

  leafNames = builtins.attrNames leaves;
  allowed = lib.concatStringsSep ", " (
    lib.filter (n: !lib.hasPrefix "groups." n) leafNames
    ++ [ "groups.<id>.enable (id: ${lib.concatStringsSep ", " (builtins.attrNames catalog.groups)})" ]
  );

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
        if name == "$schema" && builtins.isString v then
          [ ]
        else if lib.hasInfix "." k then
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
      by `rot set`, `rot group`, `rot theme`, `rot install` and `rot pkg`.
      Each key is the option of the same path under `rot` (the allowed keys
      are in /etc/rot/rot.schema.json), so setting the same option in a .nix
      file as well is a conflict; `packages` lists Nixpkgs attribute names
      added to `environment.systemPackages`. `null` reads no file.
    '';
  };

  options.rot.settingsKeys = mkOption {
    type = types.attrsOf types.str;
    default = lib.mapAttrs (_: l: l.expect) leaves;
    readOnly = true;
    internal = true;
    description = ''
      The rot.json keys this module applies (dotted option paths under
      `rot`; `packages` is a list of Nixpkgs attribute paths, not an
      option) and the values each accepts, for
      /etc/rot/schema.json and /etc/rot/rot.schema.json. rot.json may also
      hold `"$schema"`, the JSON Schema editors validate it against.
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
        fonts = lib.genAttrs (
          fontCategories
          ++ [
            "size"
            "coverage"
          ]
        ) (k: setting "appearance.fonts.${k}");
      };
      boot.splash = setting "boot.splash";
      hardware = {
        machine = setting "hardware.machine";
        nvidia = setting "hardware.nvidia";
        laptop = setting "hardware.laptop";
      };
      updates = {
        automatic = setting "updates.automatic";
        schedule = setting "updates.schedule";
      };
      groups = lib.mapAttrs (id: _: { enable = setting "groups.${id}.enable"; }) catalog.groups;
      foreign.packages = setting "foreign.packages";
      foreign.repos = setting "foreign.repos";
    };
  };
}
