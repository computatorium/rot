# Machine-readable description of Rot for tools: the `rot mcp` server,
# editors, language servers and AI agents.
#
#   /etc/rot/schema.json        every documented `rot.*` option (type,
#                               default, description, read-only), every
#                               rot.json key with its option, the desktops,
#                               groups, themes and machines of the catalog,
#                               the palettes and accents, the foreign
#                               distributions and their repository kinds
#   /etc/rot/rot.schema.json    JSON Schema (draft 2020-12) of rot.json;
#                               rot.json names it with
#                               "$schema": "file:///etc/rot/rot.schema.json",
#                               a local file, so validation works offline
#   /etc/rot/agents/AGENTS.md   how an agent manages this system
#   /etc/rot/agents/skills/rot  the same as an Agent Skill (SKILL.md)
#   /etc/rot/agents/setup.json  per-user setup steps of the installed
#                               harnesses and editors (`rot agents setup`),
#                               contributed by the ai-tools and editors groups
#
# Everything is generated at evaluation time from the option declarations of
# this very system (lib.optionAttrSetToDocList over options.rot), the catalog
# and the palette data: no import from derivation and no second copy of any
# list. The options documented are those of the evaluated system, so a
# host's own options under `rot` appear as well.
{
  config,
  options,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib) types mkOption;

  cfg = config.rot;
  system = pkgs.stdenv.hostPlatform.system;
  catalog = builtins.fromJSON cfg.catalogJson;
  distros = import ../foreign/distros.nix;
  pal = import ../../themes/palettes { inherit lib; };
  fontSizes = (import ../../themes/fonts.nix).sizes;

  root = toString ../..;
  source =
    d:
    let
      s = builtins.unsafeDiscardStringContext (toString d);
    in
    if lib.hasPrefix "${root}/" s then lib.removePrefix "${root}/" s else s;

  rendered = v: if v == null then null else v.text or (builtins.toJSON v);

  docs = lib.optionAttrSetToDocList options.rot;
  documented = lib.filter (o: o.visible && !o.internal) docs;
  optionEntry = o: {
    inherit (o) name type readOnly;
    description = o.description or null;
    default = rendered (o.default or null);
    example = rendered (o.example or null);
    declarations = map source o.declarations;
  };
  byName = lib.listToAttrs (map (o: lib.nameValuePair o.name o) docs);

  machines = lib.filter (m: m.platform == cfg.platform) catalog.machines;
  paletteIds = builtins.attrNames pal.palettes;
  accentIds = builtins.attrNames pal.accents;
  distroIds = builtins.attrNames distros;
  hexColour = "^#[0-9A-Fa-f]{6}$";
  attrPath = "^[A-Za-z0-9_][A-Za-z0-9_'+-]*([.][A-Za-z0-9_][A-Za-z0-9_'+-]*)*$";

  # JSON Schema of a NixOS option type. Values the type cannot express
  # (palette and accent ids, distribution names) come from `refine`.
  typeSchema =
    t:
    let
      nested = t.nestedTypes or { };
      subOptions = lib.filterAttrs (_: o: lib.isOption o && !(o.internal or false)) (t.getSubOptions [ ]);
    in
    if t.name == "enum" then
      { enum = t.functor.payload.values; }
    else if t.name == "bool" then
      { type = "boolean"; }
    else if
      builtins.elem t.name [
        "str"
        "nonEmptyStr"
        "singleLineStr"
        "path"
      ]
    then
      { type = "string"; }
    else if lib.hasPrefix "int" t.name || t.name == "positiveInt" || t.name == "unsignedInt" then
      { type = "integer"; }
    else if t.name == "float" || t.name == "number" || t.name == "numberPositive" then
      { type = "number"; }
    else if t.name == "nullOr" then
      let
        inner = typeSchema nested.elemType;
      in
      if inner ? enum then
        { enum = inner.enum ++ [ null ]; }
      else
        {
          anyOf = [
            inner
            { type = "null"; }
          ];
        }
    else if t.name == "listOf" then
      {
        type = "array";
        items = typeSchema nested.elemType;
      }
    else if t.name == "attrsOf" || t.name == "lazyAttrsOf" then
      {
        type = "object";
        additionalProperties = typeSchema nested.elemType;
      }
    else if t.name == "coercedTo" then
      {
        anyOf = [
          (typeSchema nested.coercedType)
          (typeSchema nested.finalType)
        ];
      }
    else if t.name == "submodule" then
      {
        type = "object";
        additionalProperties = false;
        properties = lib.mapAttrs (_: o: optionSchema o) subOptions;
      }
    else
      { };

  optionSchema =
    o: typeSchema o.type // lib.optionalAttrs (o ? description) { description = o.description; };

  refine = {
    desktop.enum = map (d: d.id) (lib.filter (d: builtins.elem system d.platforms) catalog.desktops);
    "hardware.machine".enum = map (m: m.id) machines ++ [ null ];
    "appearance.fonts.size" = {
      minimum = fontSizes.min;
      maximum = fontSizes.max;
    };
    "appearance.palette" = {
      enum = paletteIds;
    };
    "appearance.accent" = {
      anyOf = [
        { enum = [ "palette" ] ++ accentIds; }
        {
          type = "string";
          pattern = hexColour;
        }
      ];
    };
    "foreign.packages".propertyNames.enum = distroIds;
    "foreign.repos".propertyNames.enum = distroIds;
  };

  # rot.json keys: those modules/base/settings.nix applies (rot.settingsKeys),
  # each the option of the same path under `rot`, and `packages`.
  settingKeys = lib.filter (k: k != "packages") (builtins.attrNames cfg.settingsKeys);
  keySchema =
    key:
    let
      opt = lib.attrByPath (lib.splitString "." key) null options.rot;
    in
    (if opt == null then { } else optionSchema opt) // refine.${key} or { };
  packagesSchema = {
    type = "array";
    uniqueItems = true;
    items = {
      type = "string";
      pattern = attrPath;
    };
    description = "Nixpkgs attribute paths added to environment.systemPackages (`rot install`).";
  };

  # Nest dotted keys into object schemas with closed property sets.
  nest =
    leaves:
    let
      heads = lib.unique (map (k: lib.head (lib.splitString "." k)) (builtins.attrNames leaves));
      under =
        h:
        lib.mapAttrs' (k: v: lib.nameValuePair (lib.removePrefix "${h}." k) v) (
          lib.filterAttrs (k: _: lib.hasPrefix "${h}." k) leaves
        );
    in
    lib.genAttrs heads (
      h:
      leaves.${h} or {
        type = "object";
        additionalProperties = false;
        properties = nest (under h);
      }
    );

  settingsSchema = {
    "$schema" = "https://json-schema.org/draft/2020-12/schema";
    "$id" = "file:///etc/rot/rot.schema.json";
    title = "Rot host settings (rot.json)";
    description = "Explicit Rot choices of the host flake. Each key is the option of the same path under `rot`; absent keys keep their defaults. Edited by `rot set`, `rot group`, `rot install`, `rot theme set` and `rot pkg`.";
    type = "object";
    additionalProperties = false;
    properties = nest (lib.genAttrs settingKeys keySchema // { packages = packagesSchema; }) // {
      "$schema" = {
        type = "string";
        description = "The JSON Schema of this file, for editors.";
      };
    };
  };

  schema = {
    schema = 1;
    inherit system;
    inherit (cfg) platform;
    files = {
      settings = "rot.json in the host flake (${cfg.host.flake})";
      settingsSchema = "/etc/rot/rot.schema.json";
      catalog = "/etc/rot/catalog.json";
      palettes = "/etc/rot/palettes.json";
      release = "/etc/rot/release.json";
      docs = "/run/current-system/sw/share/doc/rot";
      agents = "/etc/rot/agents";
    };
    options = map optionEntry documented;
    settings =
      map (key: {
        inherit key;
        option = "rot.${key}";
        type = byName."rot.${key}".type or "unspecified";
        description = byName."rot.${key}".description or null;
        default = rendered (byName."rot.${key}".default or null);
        expect = cfg.settingsKeys.${key};
      }) settingKeys
      ++ [
        {
          key = "packages";
          option = null;
          type = "list of Nixpkgs attribute paths";
          description = packagesSchema.description;
          default = "[ ]";
          expect = cfg.settingsKeys.packages;
        }
      ];
    inherit (catalog) categories desktops themes;
    inherit machines;
    groups = map (
      g:
      g
      // {
        availableHere = builtins.elem system g.platforms;
        providedBy = lib.listToAttrs (
          lib.concatMap (
            d: lib.optional (d.provides ? ${g.id}) (lib.nameValuePair d.id d.provides.${g.id})
          ) catalog.desktops
        );
      }
    ) catalog.groups;
    palettes = {
      file = "/etc/rot/palettes.json";
      ids = paletteIds;
      accents = accentIds;
      accentFormat = hexColour;
    };
    foreign = {
      distros = lib.mapAttrsToList (id: d: {
        inherit id;
        inherit (d) name;
        availableHere = (d.image.${system} or null) != null;
        unavailable = d.unavailable or null;
        repoKinds = d.repos.kinds;
      }) distros;
      repoKinds = {
        ppa = "ppa:<owner>/<name> (Ubuntu)";
        copr = "copr:<owner>/<project> or copr:@<group>/<project> (Fedora)";
        obs = "obs:<project>/<repository> (openSUSE)";
        url = "an object with name, url, key (https address of the signing key) and fingerprint; Debian and Ubuntu also suites and components";
      };
    };
  };

  json = name: value: pkgs.writeText name (builtins.toJSON value);
in
{
  options.rot.agentSetup = mkOption {
    type = types.attrsOf (types.attrsOf types.anything);
    default = { };
    internal = true;
    description = ''
      Per-user setup of installed AI harnesses and editors, by program id,
      published as /etc/rot/agents/setup.json for `rot agents setup`:
      `{ name; group; system = [ files configured system-wide ];
      steps = [ step ... ]; }`. A step is one of
      `{ json = { file; path = [ key ... ]; value; }; }` (set a value inside
      a JSON object file, creating it), `{ link = { path; target; }; }`,
      `{ append = { file; marker; text; }; }` (append unless the file
      contains the marker) or `{ run = { argv; optional; }; }`. Paths start
      with `~/` (home) or `@config/` (`$XDG_CONFIG_HOME`, default ~/.config).
    '';
  };

  config = lib.mkIf (!cfg.installer.enable) {
    environment.etc = {
      "rot/schema.json".source = json "rot-schema.json" schema;
      "rot/rot.schema.json".source = json "rot.schema.json" settingsSchema;
      "rot/agents/AGENTS.md".source = ../../AGENTS.md;
      "rot/agents/skills/rot/SKILL.md".source = ../../skills/rot/SKILL.md;
      "rot/agents/setup.json".source = json "rot-agent-setup.json" cfg.agentSetup;
    };
  };
}
