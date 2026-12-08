# Small pure colour helpers shared by the theme packages and themes/lib.nix.
#
#   colors = import ./colors.nix { inherit lib; };
#   colors.rgb "#336699"        => { r = 51; g = 102; b = 153; }
#   colors.decimal "#336699"    => "51,102,153"        (KDE .colors files)
#   colors.bare "#336699"       => "336699"
#   colors.argb "#336699"       => "#ff336699"         (qt5ct/qt6ct)
#   colors.isColor "#336699"    => true
{ lib }:
let
  hexDigits = "[0-9a-f]";
  colorRegex = "#${hexDigits}{6}";

  isColor = v: builtins.isString v && builtins.match colorRegex v != null;

  check =
    v:
    if isColor v then
      v
    else
      throw "rot theme colours: expected a lower-case \"#rrggbb\" colour, got ${builtins.toJSON v}";

  channel = v: offset: lib.fromHexString (builtins.substring offset 2 (check v));
in
rec {
  inherit isColor;

  rgb = v: {
    r = channel v 1;
    g = channel v 3;
    b = channel v 5;
  };

  decimal =
    v:
    let
      c = rgb v;
    in
    "${toString c.r},${toString c.g},${toString c.b}";

  bare = v: builtins.substring 1 6 (check v);

  argb = v: "#ff${bare v}";
}
