# Application group `web`: one web browser and its URL/HTML associations.
#
# Every graphical profile gets Firefox through the upstream
# `programs.firefox` module (policies.json with upstream's
# DisableAppUpdate, native-messaging hosts such as Plasma's browser
# integration). No profile ships a second browser:
#
#   gnome   core-apps installs Epiphany; it is excluded whether or not this
#           group is enabled (replaced by Firefox, or removed with the group).
#   others  no native browser at this Nixpkgs revision (Plasma's optional
#           package set has no Konqueror/Falkon; Xfce, LXQt, MATE and Cinnamon
#           ship none).
#
# MIME/URI defaults name the desktop file shipped by the Firefox wrapper
# (`firefox.desktop`, from `applicationName = "firefox"`).
{
  config,
  lib,
  pkgs,
  ...
}:
let
  g = import ./lib.nix { inherit config lib; };

  browserDesktop = "firefox.desktop";
in
{
  config = lib.mkMerge [
    (lib.mkIf (g.enabled "web") {
      programs.firefox.enable = lib.mkDefault true;

      xdg.mime.defaultApplications = {
        "x-scheme-handler/http" = browserDesktop;
        "x-scheme-handler/https" = browserDesktop;
        "text/html" = browserDesktop;
        "application/xhtml+xml" = browserDesktop;
      };
    })

    # GNOME: one browser. Epiphany is part of services.gnome.core-apps and is
    # removable through the upstream exclusion list.
    (lib.mkIf (g.on "gnome") {
      environment.gnome.excludePackages = [ pkgs.epiphany ];
    })
  ];
}
