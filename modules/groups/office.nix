# Application group `office`: word processing, spreadsheets, presentations.
#
# LibreOffice is the office suite on every graphical profile; no full
# desktop ships one natively, so nothing is removed when the group is
# disabled. The VCL backend follows the toolkit of the session:
#   plasma, lxqt                       `libreoffice-qt` (Qt 6/KF6 integration)
#   every other graphical profile      `libreoffice` (GTK 3)
# Both are the `stable` variant at this revision (`libreoffice-fresh`,
# `libreoffice-qt6-*` and `-still` are deprecated aliases).
#
# The metric-compatible font families Liberation (Arial/Times New
# Roman/Courier New), Carlito (Calibri) and Caladea (Cambria) are added so
# documents from other office suites keep their layout.
#
# LibreOffice's desktop entries are installed unversioned and unprefixed:
# writer.desktop, calc.desktop, impress.desktop, draw.desktop, math.desktop.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  g = import ./lib.nix { inherit config lib; };

  qtSession = g.on "plasma" || g.on "lxqt";
  libreoffice = if qtSession then pkgs.libreoffice-qt else pkgs.libreoffice;

  associate = desktopFile: types: lib.genAttrs types (_: desktopFile);
in
{
  config = lib.mkIf (g.enabled "office") {
    environment.systemPackages = [ libreoffice ];

    fonts.packages = with pkgs; [
      liberation_ttf
      carlito
      caladea
    ];

    xdg.mime.defaultApplications =
      associate "writer.desktop" [
        "application/vnd.oasis.opendocument.text"
        "application/vnd.oasis.opendocument.text-template"
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
        "application/msword"
        "application/rtf"
      ]
      // associate "calc.desktop" [
        "application/vnd.oasis.opendocument.spreadsheet"
        "application/vnd.oasis.opendocument.spreadsheet-template"
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template"
        "application/vnd.ms-excel"
      ]
      // associate "impress.desktop" [
        "application/vnd.oasis.opendocument.presentation"
        "application/vnd.oasis.opendocument.presentation-template"
        "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        "application/vnd.openxmlformats-officedocument.presentationml.template"
        "application/vnd.ms-powerpoint"
      ]
      // associate "draw.desktop" [
        "application/vnd.oasis.opendocument.graphics"
        "application/vnd.oasis.opendocument.graphics-template"
      ]
      // associate "math.desktop" [ "application/vnd.oasis.opendocument.formula" ];
  };
}
