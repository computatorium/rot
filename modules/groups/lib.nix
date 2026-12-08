# Helpers shared by the application group modules. Not a NixOS module; a
# group imports it inside its own `let`:
#
#   g = import ./lib.nix { inherit config lib; };
#
#   g.enabled "files"   rot.groups.files.enable
#   g.lean              the desktop's catalog preset is `lean`
#   g.on "xfce"         rot.desktop == "xfce"
#   g.removeNative "files" { plasma = [ ... ]; mate = [ ... ]; }
#     => while the group is disabled, adds the listed packages to the active
#        full desktop's upstream exclusion list
#        (environment.{plasma6,gnome,xfce,lxqt,mate,cinnamon}.excludePackages).
#
# Groups marked `graphical` in the catalog need no graphical check of their
# own: modules/options.nix refuses them on the console desktop.
{ config, lib }:
let
  cfg = config.rot;
  preset = (import ../../catalog.nix).desktops.${cfg.desktop}.preset;

  # Upstream exclusion option of each full desktop. Attribute names are
  # static, so the definitions below never depend on the configuration's
  # own values for their shape.
  excludeOption = {
    plasma = "plasma6";
    gnome = "gnome";
    xfce = "xfce";
    lxqt = "lxqt";
    mate = "mate";
    cinnamon = "cinnamon";
  };
in
{
  enabled = id: cfg.groups.${id}.enable;
  lean = preset == "lean";
  graphical = preset != "console";
  on = id: cfg.desktop == id;

  removeNative =
    id: perDesktop:
    lib.mkIf (!cfg.groups.${id}.enable) (
      lib.mkMerge (
        lib.mapAttrsToList (
          desktop: packages:
          lib.mkIf (cfg.desktop == desktop) {
            environment.${excludeOption.${desktop}}.excludePackages = packages;
          }
        ) perDesktop
      )
    );
}
