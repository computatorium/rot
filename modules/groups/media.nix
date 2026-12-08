# Application group `media`: basic audio and video playback.
#
# Lean profiles (Rot's choice): mpv (the `pkgs.mpv` wrapper, `mpv.desktop`),
# which plays audio and video with its own on-screen controller and no
# background service.
#
# Full profiles keep their native players and gain only what is missing:
#   plasma    Elisa (music only)               -> Haruna added for video
#   gnome     Showtime, Decibels, Music        (removable)
#   xfce      Parole                           (removable)
#   lxqt      none                             -> mpv added
#   mate      none (mate-media is the volume control and stays) -> mpv added
#   cinnamon  Celluloid                        (removable)
{
  config,
  lib,
  pkgs,
  ...
}:
let
  g = import ./lib.nix { inherit config lib; };
  enabled = g.enabled "media";

  # Globs are expanded against shared-mime-info's type list when
  # /etc/xdg/mimeapps.list is generated.
  mpvDefaults = lib.genAttrs [
    "video/*"
    "audio/*"
    "application/ogg"
  ] (_: "mpv.desktop");
in
{
  config = lib.mkMerge [
    (lib.mkIf (enabled && (g.lean || g.on "lxqt" || g.on "mate")) {
      environment.systemPackages = [ pkgs.mpv ];
      xdg.mime.defaultApplications = mpvDefaults;
    })

    (lib.mkIf (enabled && g.on "plasma") {
      environment.systemPackages = [ pkgs.haruna ];
    })

    # Removals when the group is disabled on a full desktop.
    (g.removeNative "media" {
      plasma = [ pkgs.kdePackages.elisa ];
      gnome = with pkgs; [
        showtime
        decibels
        gnome-music
      ];
      xfce = [ pkgs.parole ];
      cinnamon = [ pkgs.celluloid ];
    })
  ];
}
