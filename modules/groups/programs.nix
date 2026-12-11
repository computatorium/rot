# Program tables of the `ai-tools` and `editors` groups. Not a NixOS module;
# a group imports it inside its own `let`:
#
#   import ./programs.nix {
#     inherit lib pkgs graphical;
#     group = "editors";
#     table = { <id> = { name; package = pkgs: drv; unfree ? [ ];
#                        graphical ? false; etc ? { }; nixos ? { };
#                        steps ? [ ]; }; ... };
#     chosen = [ <id> ... ];
#   }
#
# => { config = <module config, to wrap in the group's `lib.mkIf`>; }
#
# The chosen programs are installed when available for this platform (and,
# when marked graphical, on a graphical desktop); the others are skipped
# with a warning. `unfree` names are allowed for every chosen program, so
# the list does not depend on the package set it configures. `etc` files
# are defaults a host can replace; `nixos` is merged as configuration;
# `steps` go to /etc/rot/agents/setup.json (rot.agentSetup).
{
  lib,
  pkgs,
  graphical,
  group,
  table,
  chosen,
}:
let
  entries = lib.mapAttrs (id: p: p // { inherit id; }) table;
  wanted = map (id: entries.${id}) chosen;
  package = p: if p ? package then p.package pkgs else null;
  usable =
    p:
    (graphical || !(p.graphical or false))
    && (package p == null || lib.meta.availableOn pkgs.stdenv.hostPlatform (package p));
  installed = lib.filter usable wanted;
  skipped = lib.filter (p: !usable p) wanted;
  # Over the whole table, so the shape of the configuration never depends
  # on the configuration itself.
  each =
    f:
    lib.mkMerge (
      lib.mapAttrsToList (id: p: lib.mkIf (builtins.elem id chosen && usable p) (f p)) entries
    );
in
{
  config = lib.mkMerge [
    (each (p: p.nixos or { }))
    {
      nixpkgs.config.allowUnfreePackages = lib.concatMap (p: p.unfree or [ ]) wanted;

      environment.systemPackages = lib.filter (d: d != null) (map package installed);

      environment.etc = each (p: lib.mapAttrs (_: lib.mkDefault) (p.etc or { }));

      rot.agentSetup = each (p: {
        ${p.id} = {
          inherit (p) name;
          inherit group;
          system = map (f: "/etc/${f}") (builtins.attrNames (p.etc or { }));
          steps = p.steps or [ ];
        };
      });

      warnings = map (
        p:
        "rot.groups.${group}.programs: ${p.id} (${p.name}) is skipped: ${
          if (p.graphical or false) && !graphical then
            "it needs a graphical desktop"
          else
            "it is not available on ${pkgs.stdenv.hostPlatform.system}"
        }."
      ) skipped;
    }
  ];
}
