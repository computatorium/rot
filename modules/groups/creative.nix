# Application group `creative`: raster graphics, vector graphics and audio
# editing.
#
#   - GIMP 3 (`gimp`; `gimp3` is an alias and GIMP 2 has been removed)
#   - Inkscape
#   - Audacity (`audacity`; `audacity_4` is an alias)
#
# The applications declare their own file types; viewer and player
# defaults set by the viewers and media groups stay in place, so opening an
# image still views it and editing is an explicit "Open with".
{
  config,
  lib,
  pkgs,
  ...
}:
{
  config = lib.mkIf config.rot.groups.creative.enable {
    environment.systemPackages = with pkgs; [
      gimp
      inkscape
      audacity
    ];
  };
}
