# Application group `appearance-extras`: additional themes and fonts beyond
# the appearance core (modules/appearance), which already provides the Rot
# icon themes over Papirus, the GTK/Qt themes and the default font set.
#
# A small, curated set of established projects:
#   icons    Numix Circle (with its Numix base theme, which it inherits) and
#            Kora. Both are complete Freedesktop themes; Tela is not
#            included because its package installs every colour variant.
#   cursors  Bibata (Modern/Original, several colours) and DMZ (white and
#            black), the classic X11 cursor theme.
#   fonts    Noto Sans/Serif (Latin, Greek, Cyrillic and most other scripts)
#            and Noto Sans CJK (Chinese, Japanese, Korean). The UI and
#            monospace families (Inter, JetBrains Mono) are already part of
#            the appearance core.
#
# Nothing is selected automatically: the themes become available in each
# desktop's own appearance settings (or GTK/Qt settings tools), and the
# fonts in every font chooser. Packages that are already present through
# the appearance core or a desktop are deduplicated by the system profile.
{
  config,
  lib,
  pkgs,
  ...
}:
{
  config = lib.mkIf config.rot.groups.appearance-extras.enable {
    environment.systemPackages = with pkgs; [
      numix-icon-theme
      numix-icon-theme-circle
      kora-icon-theme
      bibata-cursors
      vanilla-dmz
    ];

    fonts.packages = with pkgs; [
      noto-fonts
      noto-fonts-cjk-sans
    ];
  };
}
