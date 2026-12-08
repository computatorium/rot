# Rot appearance palette: plain data, no functions.
#
# Every theme/mode has exactly the same keys:
#
#   background text focused unfocused separator   the specified Rot tokens
#   surface         raised panels: header bars, popovers, menus, tooltips
#   muted           secondary text and inactive titles
#   selection       selected rows and highlighted list items (gray, not inverted)
#   selectionText   text on `selection`
#   urgent          urgent/destructive state background (inverted)
#   urgentText      text on `urgent`
#   font            UI font family        (nixpkgs `inter`)
#   monoFont        monospace family      (nixpkgs `jetbrains-mono`)
#   fontSize        point size, integer   (compact UI size)
#
# Colours are "#rrggbb" in lower case. State is never colour alone: urgent and
# active states are also distinguished by inversion, weight or a text label in
# the consumers.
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
in
{
  rot-minimal = {
    dark = {
      background = "#000000";
      text = "#ffffff";
      focused = "#ffffff";
      unfocused = "#777777";
      separator = "#333333";
      surface = "#111111";
      muted = "#aaaaaa";
      selection = "#444444";
      selectionText = "#ffffff";
      urgent = "#ffffff";
      urgentText = "#000000";
    }
    // fonts;
    light = {
      background = "#ffffff";
      text = "#000000";
      focused = "#000000";
      unfocused = "#888888";
      separator = "#cccccc";
      surface = "#f2f2f2";
      muted = "#555555";
      selection = "#c4c4c4";
      selectionText = "#000000";
      urgent = "#000000";
      urgentText = "#ffffff";
    }
    // fonts;
  };

  rot-contrast = {
    dark = {
      background = "#000000";
      text = "#ffffff";
      focused = "#ffffff";
      unfocused = "#aaaaaa";
      separator = "#666666";
      surface = "#141414";
      muted = "#cccccc";
      selection = "#555555";
      selectionText = "#ffffff";
      urgent = "#ffffff";
      urgentText = "#000000";
    }
    // fonts;
    light = {
      background = "#ffffff";
      text = "#000000";
      focused = "#000000";
      unfocused = "#555555";
      separator = "#888888";
      surface = "#f0f0f0";
      muted = "#333333";
      selection = "#b0b0b0";
      selectionText = "#000000";
      urgent = "#000000";
      urgentText = "#ffffff";
    }
    // fonts;
  };
}
