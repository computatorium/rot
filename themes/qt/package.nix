# Rot colour schemes for Qt, for the configured palette and accent:
#
#   share/color-schemes/Rot{Dark,Light}.colors   KDE / Plasma
#   share/qt5ct/colors/Rot-{Dark,Light}.conf     qt5ct
#   share/qt6ct/colors/Rot-{Dark,Light}.conf     qt6ct
#   share/lxqt/palettes/Rot-{Dark,Light}         LXQt
#
# (one file per variant of the palette). All files are rendered from the
# palette's roles with the explicit templates below. Link, positive, neutral
# and negative roles use the palette's state colours where they are readable
# on the background and the text colour otherwise; Qt and KDE also show those
# states with underlines, icons and text.
{
  lib,
  runCommandLocal,
  appearance ? {
    theme = "rot";
    palette = "rot-minimal";
    accent = "palette";
    mode = "dark";
  },
}:
let
  pal = import ../palettes { inherit lib; };
  colors = pal.colors;
  dec = colors.decimal;
  argb = colors.argb;
  look = pal.resolve (appearance // { theme = "rot"; });

  variants = map (mode: rec {
    inherit mode;
    p = look.roles mode;
    Mode = if mode == "dark" then "Dark" else "Light";
    kdeName = "Rot${Mode}";
    qtName = "Rot-${Mode}";
    label = "Rot ${Mode} (${(look.entry mode).name})";
  }) look.modes;

  fgOf = p: c: if colors.contrast c p.background >= 4.5 then c else p.text;

  # One KDE colour set. Decoration colours mark focus/hover with the
  # foreground colour, which KDE draws as outlines.
  kdeSet =
    p:
    {
      bg,
      bgAlt,
      fg,
      fgInactive,
    }:
    let
      state = b: c: if colors.contrast c b >= 4.5 then c else fg;
      link = b: state b p.accentFg;
    in
    ''
      BackgroundAlternate=${dec bgAlt}
      BackgroundNormal=${dec bg}
      DecorationFocus=${dec p.accent}
      DecorationHover=${dec p.unfocused}
      ForegroundActive=${dec fg}
      ForegroundInactive=${dec fgInactive}
      ForegroundLink=${dec (link bg)}
      ForegroundNegative=${dec (state bg p.urgent)}
      ForegroundNeutral=${dec (state bg p.warning)}
      ForegroundNormal=${dec fg}
      ForegroundPositive=${dec (state bg p.success)}
      ForegroundVisited=${dec fgInactive}
    '';

  kdeColors =
    v:
    let
      p = v.p;
      normal = {
        bg = p.background;
        bgAlt = p.surface;
        fg = p.text;
        fgInactive = p.muted;
      };
      raised = {
        bg = p.surface;
        bgAlt = p.background;
        fg = p.text;
        fgInactive = p.muted;
      };
      # Complementary areas (lock screen, OSDs) use the opposite variant
      # where the palette has one.
      other = if v.mode == "dark" then "light" else "dark";
      inverse = if builtins.elem other look.modes then look.roles other else p;
    in
    ''
      [ColorEffects:Disabled]
      Color=${dec p.unfocused}
      ColorAmount=0
      ColorEffect=0
      ContrastAmount=0.65
      ContrastEffect=1
      IntensityAmount=0.1
      IntensityEffect=2

      [ColorEffects:Inactive]
      ChangeSelectionColor=false
      Color=${dec p.unfocused}
      ColorAmount=0
      ColorEffect=0
      ContrastAmount=0
      ContrastEffect=0
      Enable=false
      IntensityAmount=0
      IntensityEffect=0

      [Colors:Button]
      ${kdeSet p raised}
      [Colors:Complementary]
      ${kdeSet inverse {
        bg = inverse.background;
        bgAlt = inverse.surface;
        fg = inverse.text;
        fgInactive = inverse.muted;
      }}
      [Colors:Header]
      ${kdeSet p raised}
      [Colors:Header][Inactive]
      ${kdeSet p normal}
      [Colors:Selection]
      ${kdeSet p {
        bg = p.selection;
        bgAlt = p.selection;
        fg = p.selectionText;
        fgInactive = p.selectionText;
      }}
      [Colors:Tooltip]
      ${kdeSet p raised}
      [Colors:View]
      ${kdeSet p normal}
      [Colors:Window]
      ${kdeSet p normal}
      [General]
      ColorScheme=${v.kdeName}
      Name=${v.label}
      shadeSortColumn=true

      [KDE]
      contrast=4

      [WM]
      activeBackground=${dec p.background}
      activeBlend=${dec p.text}
      activeForeground=${dec p.text}
      inactiveBackground=${dec p.background}
      inactiveBlend=${dec p.muted}
      inactiveForeground=${dec p.muted}
    '';

  # QPalette::ColorRole order (Qt 5.12+): WindowText Button Light Midlight Dark
  # Mid Text BrightText ButtonText Base Window Shadow Highlight
  # HighlightedText Link LinkVisited AlternateBase NoRole ToolTipBase
  # ToolTipText PlaceholderText. qt6ct appends Accent = Highlight itself.
  qtRoles =
    p:
    {
      fg,
      text,
      placeholder,
    }:
    lib.concatMapStringsSep ", " argb [
      fg # WindowText
      p.surface # Button
      p.unfocused # Light
      p.separator # Midlight
      p.separator # Dark
      p.unfocused # Mid
      text # Text
      p.urgentText # BrightText
      fg # ButtonText
      p.background # Base
      p.background # Window
      p.background # Shadow
      p.selection # Highlight
      p.selectionText # HighlightedText
      (fgOf p p.accentFg) # Link
      p.muted # LinkVisited
      p.surface # AlternateBase
      p.background # NoRole
      p.surface # ToolTipBase
      p.text # ToolTipText
      placeholder # PlaceholderText
    ];

  qtctColors =
    v:
    let
      p = v.p;
      active = qtRoles p {
        fg = p.text;
        text = p.text;
        placeholder = p.muted;
      };
      disabled = qtRoles p {
        fg = p.unfocused;
        text = p.unfocused;
        placeholder = p.unfocused;
      };
    in
    ''
      [ColorScheme]
      active_colors=${active}
      disabled_colors=${disabled}
      inactive_colors=${active}
    '';

  lxqtPalette = v: ''
    [Palette]
    base_color=${v.p.background}
    highlight_color=${v.p.selection}
    highlighted_text_color=${v.p.selectionText}
    link_color=${fgOf v.p v.p.accentFg}
    link_visited_color=${v.p.muted}
    text_color=${v.p.text}
    window_color=${v.p.background}
    window_text_color=${v.p.text}
    tooltip_base_color=${v.p.surface}
    tooltip_text_color=${v.p.text}
  '';

  files = lib.listToAttrs (
    lib.concatMap (v: [
      (lib.nameValuePair "color-schemes/${v.kdeName}.colors" (kdeColors v))
      (lib.nameValuePair "qt5ct/colors/${v.qtName}.conf" (qtctColors v))
      (lib.nameValuePair "qt6ct/colors/${v.qtName}.conf" (qtctColors v))
      (lib.nameValuePair "lxqt/palettes/${v.qtName}" (lxqtPalette v))
    ]) variants
  );
in
runCommandLocal "rot-qt-colors"
  {
    meta = {
      description = "Rot colour schemes for KDE, qt5ct, qt6ct and LXQt for one Rot palette";
      license = lib.licenses.cc-by-sa-40;
      platforms = lib.platforms.linux;
    };
  }
  ''
    ${lib.concatStrings (
      lib.mapAttrsToList (path: text: ''
        mkdir -p "$(dirname "$out/share/${path}")"
        cat > "$out/share/${path}" <<'ROT_QT_EOF'
        ${text}
        ROT_QT_EOF
      '') files
    )}
  ''
