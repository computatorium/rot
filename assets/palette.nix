# Rot's own palettes: plain data, no functions.
#
# Each palette has a `name` and one attribute set per variant (`dark`,
# `light`) in the format every palette uses (themes/palettes): the base16
# colours base00-base0F, here also base24's base10-base17 (bright ANSI
# colours), and the Rot roles that consumers render. For schemes from
# tinted-theming the roles are derived from the base16 colours
# (themes/palettes/default.nix); Rot's palettes define them exactly:
#
#   background text unfocused separator   the specified Rot tokens
#   surface         raised panels: header bars, popovers, menus, tooltips
#   muted           secondary text and inactive titles
#   selection       selected rows and highlighted list items (gray)
#   selectionText   text on `selection`
#   urgent          urgent/destructive state background (inverted)
#   urgentText      text on `urgent`
#   warning         warning state background
#   warningText     text on `warning`
#   success         success state background (inverted)
#   successText     text on `success`
#   accent          the palette's own accent: focused borders, active items
#                   (`rot.appearance.accent = "palette"`)
#   console         the Linux console's 16 colours (bare hex, VGA order)
#   font            UI font family        (nixpkgs `inter`)
#   monoFont        monospace family      (nixpkgs `jetbrains-mono`)
#   fontSize        point size, integer   (compact UI size)
#
# Colours are "#rrggbb" in lower case. base08-base0F and base12-base17 are
# the terminal's ANSI colours: restrained hues, lighter on the dark
# background and darker on the light one. State is never colour alone:
# urgent and active states are also distinguished by inversion, weight or a
# text label in the consumers.
#
# rot-contrast keeps rot-minimal's background and text and strengthens the
# lines and secondary text for low-contrast panels and projectors:
#   unfocused  #777777 -> #aaaaaa (dark)   #888888 -> #555555 (light)
#   separator  #333333 -> #666666 (dark)   #cccccc -> #888888 (light)
#
# Contrast against the background (WCAG 2): text, muted text and selection
# text stay at or above 4.5:1. Unfocused borders are non-text indicators and
# stay at or above 3:1 (rot-minimal light #888888 is 3.5:1, every other
# unfocused colour is 4.5:1 or more); separators are decorative.
let
  fonts = {
    font = "Inter";
    monoFont = "JetBrains Mono";
    fontSize = 10;
  };

  # Linux console: a luminance-ordered gray ramp instead of colours, the same
  # for both modes (console programs assume a dark background). Hues stay
  # distinguishable by brightness and programs keep their text attributes.
  console = [
    "000000"
    "a6a6a6"
    "c6c6c6"
    "e2e2e2"
    "8c8c8c"
    "b4b4b4"
    "d4d4d4"
    "ffffff"
    "777777"
    "bdbdbd"
    "d8d8d8"
    "f0f0f0"
    "a4a4a4"
    "c8c8c8"
    "e4e4e4"
    "ffffff"
  ];

  darkHues = {
    base08 = "#e06c6c";
    base09 = "#d8915c";
    base0A = "#d0b060";
    base0B = "#6cb86c";
    base0C = "#60b8b8";
    base0D = "#7a9ee0";
    base0E = "#c08ad8";
    base0F = "#b07a5a";
    base10 = "#000000";
    base11 = "#000000";
    base12 = "#ff9090";
    base13 = "#f0d080";
    base14 = "#90d890";
    base15 = "#90e0e0";
    base16 = "#a0c0ff";
    base17 = "#e0b0ff";
  };

  lightHues = {
    base08 = "#b01c1c";
    base09 = "#a85a14";
    base0A = "#7a5a00";
    base0B = "#1c721c";
    base0C = "#0a6a6a";
    base0D = "#1c4fb0";
    base0E = "#7a2a9a";
    base0F = "#7a4a2a";
    base10 = "#ffffff";
    base11 = "#ffffff";
    base12 = "#d03030";
    base13 = "#906c00";
    base14 = "#2a8a2a";
    base15 = "#107e7e";
    base16 = "#2a62d0";
    base17 = "#9030b8";
  };

  dark =
    {
      surface,
      selection,
      unfocused,
      muted,
      separator,
    }:
    {
      base00 = "#000000";
      base01 = surface;
      base02 = selection;
      base03 = unfocused;
      base04 = muted;
      base05 = "#ffffff";
      base06 = "#ffffff";
      base07 = "#ffffff";

      background = "#000000";
      text = "#ffffff";
      accent = "#ffffff";
      inherit
        surface
        selection
        unfocused
        muted
        separator
        console
        ;
      selectionText = "#ffffff";
      urgent = "#ffffff";
      urgentText = "#000000";
      warning = selection;
      warningText = "#ffffff";
      success = "#ffffff";
      successText = "#000000";
    }
    // darkHues
    // fonts;

  light =
    {
      surface,
      selection,
      unfocused,
      muted,
      separator,
    }:
    {
      base00 = "#ffffff";
      base01 = surface;
      base02 = selection;
      base03 = unfocused;
      base04 = muted;
      base05 = "#000000";
      base06 = "#000000";
      base07 = "#000000";

      background = "#ffffff";
      text = "#000000";
      accent = "#000000";
      inherit
        surface
        selection
        unfocused
        muted
        separator
        console
        ;
      selectionText = "#000000";
      urgent = "#000000";
      urgentText = "#ffffff";
      warning = selection;
      warningText = "#000000";
      success = "#000000";
      successText = "#ffffff";
    }
    // lightHues
    // fonts;
in
{
  rot-minimal = {
    name = "Rot Minimal";
    dark = dark {
      surface = "#111111";
      selection = "#444444";
      unfocused = "#777777";
      muted = "#aaaaaa";
      separator = "#333333";
    };
    light = light {
      surface = "#f2f2f2";
      selection = "#c4c4c4";
      unfocused = "#888888";
      muted = "#555555";
      separator = "#cccccc";
    };
  };

  rot-contrast = {
    name = "Rot Contrast";
    dark = dark {
      surface = "#141414";
      selection = "#555555";
      unfocused = "#aaaaaa";
      muted = "#cccccc";
      separator = "#666666";
    };
    light = light {
      surface = "#f0f0f0";
      selection = "#b0b0b0";
      unfocused = "#555555";
      muted = "#333333";
      separator = "#888888";
    };
  };
}
