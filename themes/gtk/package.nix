# Rot GTK themes on top of adw-gtk3:
#
#   share/themes/Rot-Minimal{,-Dark}/    share/themes/Rot-Contrast{,-Dark}/
#     index.theme
#     gtk-3.0/gtk.css, gtk-dark.css      @import adw-gtk3, then @define-color overrides
#     gtk-4.0/gtk.css, gtk-dark.css      the same for plain GTK4 applications
#     xfwm4/                             Xfce window borders (XPM + themerc)
#     openbox-3/themerc                  Openbox window borders
#     metacity-1/metacity-theme-1.xml    Marco (MATE) window borders
#
# Only adw-gtk3's public named colours are overridden; widget geometry and
# assets stay upstream's. libadwaita applications never load GTK themes: they
# follow org.gnome.desktop.interface color-scheme only, which Rot sets.
{
  lib,
  stdenvNoCC,
  adw-gtk3,
  python3,
  palette,
}:
let
  colors = import ../colors.nix { inherit lib; };

  variants = [
    {
      theme = "rot-minimal";
      dir = "Rot-Minimal";
      label = "Rot Minimal";
    }
    {
      theme = "rot-contrast";
      dir = "Rot-Contrast";
      label = "Rot Contrast";
    }
  ];

  adwDir = dark: "${adw-gtk3}/share/themes/adw-gtk3${lib.optionalString dark "-dark"}";

  # Named colours used by adw-gtk3 (src/sass/_defaults.scss, v6.5).
  colorDefinitions = p: ''
    @define-color accent_bg_color ${p.focused};
    @define-color accent_fg_color ${p.background};
    @define-color accent_color ${p.text};
    @define-color destructive_bg_color ${p.urgent};
    @define-color destructive_fg_color ${p.urgentText};
    @define-color destructive_color ${p.text};
    @define-color success_bg_color ${p.focused};
    @define-color success_fg_color ${p.background};
    @define-color success_color ${p.text};
    @define-color warning_bg_color ${p.focused};
    @define-color warning_fg_color ${p.background};
    @define-color warning_color ${p.text};
    @define-color error_bg_color ${p.urgent};
    @define-color error_fg_color ${p.urgentText};
    @define-color error_color ${p.text};
    @define-color window_bg_color ${p.background};
    @define-color window_fg_color ${p.text};
    @define-color view_bg_color ${p.background};
    @define-color view_fg_color ${p.text};
    @define-color headerbar_bg_color ${p.surface};
    @define-color headerbar_fg_color ${p.text};
    @define-color headerbar_border_color ${p.separator};
    @define-color headerbar_backdrop_color ${p.background};
    @define-color headerbar_shade_color ${p.separator};
    @define-color headerbar_darker_shade_color ${p.separator};
    @define-color sidebar_bg_color ${p.surface};
    @define-color sidebar_fg_color ${p.text};
    @define-color sidebar_backdrop_color ${p.background};
    @define-color sidebar_shade_color ${p.separator};
    @define-color sidebar_border_color ${p.separator};
    @define-color secondary_sidebar_bg_color ${p.surface};
    @define-color secondary_sidebar_fg_color ${p.text};
    @define-color secondary_sidebar_backdrop_color ${p.background};
    @define-color secondary_sidebar_shade_color ${p.separator};
    @define-color secondary_sidebar_border_color ${p.separator};
    @define-color card_bg_color ${p.surface};
    @define-color card_fg_color ${p.text};
    @define-color card_shade_color ${p.separator};
    @define-color dialog_bg_color ${p.surface};
    @define-color dialog_fg_color ${p.text};
    @define-color popover_bg_color ${p.surface};
    @define-color popover_fg_color ${p.text};
    @define-color popover_shade_color ${p.separator};
    @define-color thumbnail_bg_color ${p.surface};
    @define-color thumbnail_fg_color ${p.text};
    @define-color shade_color ${p.separator};
    @define-color scrollbar_outline_color ${p.background};
    @define-color panel_bg_color ${p.background};
    @define-color panel_fg_color ${p.text};
  '';

  gtk3Css =
    p: dark:
    ''
      /* Rot: adw-gtk3 with the Rot palette. Generated from assets/palette.nix. */
      @import url("file://${adwDir dark}/gtk-3.0/gtk.css");

    ''
    + colorDefinitions p;

  # adw-gtk3's gtk-4.0 theme maps CSS custom properties to the same named
  # colours; the accent is set through custom properties as well.
  gtk4Css =
    p: dark:
    ''
      /* Rot: adw-gtk3 (GTK 4, non-libadwaita applications) with the Rot palette. */
      @import url("file://${adwDir dark}/gtk-4.0/gtk.css");

    ''
    + colorDefinitions p
    + ''

      :root {
        --accent-bg-color: ${p.focused};
        --accent-fg-color: ${p.background};
        --accent-color: ${p.text};
      }
    '';

  indexTheme = name: label: dark: ''
    [Desktop Entry]
    Type=X-GNOME-Metatheme
    Name=${name}
    Comment=${label} ${if dark then "dark" else "light"}: black, white and gray on adw-gtk3
    Encoding=UTF-8

    [X-GNOME-Metatheme]
    GtkTheme=${name}
    MetacityTheme=${name}
    IconTheme=${if dark then "Rot-Dark" else "Rot-Light"}
    CursorTheme=Adwaita
    ButtonLayout=menu:minimize,maximize,close
  '';

  openboxThemerc = p: ''
    # Rot Openbox theme, generated from assets/palette.nix.
    border.width: 1
    padding.width: 4
    padding.height: 3
    window.handle.width: 0
    window.client.padding.width: 0
    window.client.padding.height: 0
    window.label.text.justify: center

    window.active.border.color: ${p.focused}
    window.active.client.color: ${p.background}
    window.active.title.separator.color: ${p.separator}
    window.active.title.bg: Flat Solid
    window.active.title.bg.color: ${p.background}
    window.active.label.bg: ParentRelative
    window.active.label.text.color: ${p.text}
    window.active.label.text.font: shadow=n
    window.active.handle.bg: Flat Solid
    window.active.handle.bg.color: ${p.background}
    window.active.grip.bg: Flat Solid
    window.active.grip.bg.color: ${p.background}
    window.active.button.unpressed.bg: ParentRelative
    window.active.button.unpressed.image.color: ${p.text}
    window.active.button.hover.bg: Flat Solid
    window.active.button.hover.bg.color: ${p.selection}
    window.active.button.hover.image.color: ${p.selectionText}
    window.active.button.pressed.bg: Flat Solid
    window.active.button.pressed.bg.color: ${p.focused}
    window.active.button.pressed.image.color: ${p.background}
    window.active.button.disabled.bg: ParentRelative
    window.active.button.disabled.image.color: ${p.unfocused}
    window.active.button.toggled.unpressed.bg: ParentRelative
    window.active.button.toggled.unpressed.image.color: ${p.text}
    window.active.button.toggled.hover.bg: Flat Solid
    window.active.button.toggled.hover.bg.color: ${p.selection}
    window.active.button.toggled.hover.image.color: ${p.selectionText}
    window.active.button.toggled.pressed.bg: Flat Solid
    window.active.button.toggled.pressed.bg.color: ${p.focused}
    window.active.button.toggled.pressed.image.color: ${p.background}

    window.inactive.border.color: ${p.unfocused}
    window.inactive.client.color: ${p.background}
    window.inactive.title.separator.color: ${p.separator}
    window.inactive.title.bg: Flat Solid
    window.inactive.title.bg.color: ${p.background}
    window.inactive.label.bg: ParentRelative
    window.inactive.label.text.color: ${p.muted}
    window.inactive.label.text.font: shadow=n
    window.inactive.handle.bg: Flat Solid
    window.inactive.handle.bg.color: ${p.background}
    window.inactive.grip.bg: Flat Solid
    window.inactive.grip.bg.color: ${p.background}
    window.inactive.button.unpressed.bg: ParentRelative
    window.inactive.button.unpressed.image.color: ${p.muted}
    window.inactive.button.hover.bg: Flat Solid
    window.inactive.button.hover.bg.color: ${p.selection}
    window.inactive.button.hover.image.color: ${p.selectionText}
    window.inactive.button.pressed.bg: Flat Solid
    window.inactive.button.pressed.bg.color: ${p.focused}
    window.inactive.button.pressed.image.color: ${p.background}
    window.inactive.button.disabled.bg: ParentRelative
    window.inactive.button.disabled.image.color: ${p.separator}
    window.inactive.button.toggled.unpressed.bg: ParentRelative
    window.inactive.button.toggled.unpressed.image.color: ${p.muted}
    window.inactive.button.toggled.hover.bg: Flat Solid
    window.inactive.button.toggled.hover.bg.color: ${p.selection}
    window.inactive.button.toggled.hover.image.color: ${p.selectionText}
    window.inactive.button.toggled.pressed.bg: Flat Solid
    window.inactive.button.toggled.pressed.bg.color: ${p.focused}
    window.inactive.button.toggled.pressed.image.color: ${p.background}

    menu.border.width: 1
    menu.border.color: ${p.unfocused}
    menu.separator.color: ${p.separator}
    menu.separator.width: 1
    menu.separator.padding.width: 4
    menu.separator.padding.height: 2
    menu.title.bg: Flat Solid
    menu.title.bg.color: ${p.surface}
    menu.title.text.color: ${p.text}
    menu.title.text.justify: left
    menu.title.text.font: shadow=n
    menu.items.bg: Flat Solid
    menu.items.bg.color: ${p.surface}
    menu.items.text.color: ${p.text}
    menu.items.disabled.text.color: ${p.unfocused}
    menu.items.active.bg: Flat Solid
    menu.items.active.bg.color: ${p.selection}
    menu.items.active.text.color: ${p.selectionText}
    menu.items.active.disabled.text.color: ${p.unfocused}
    menu.items.font: shadow=n
    menu.bullet.image.color: ${p.text}
    menu.bullet.selected.image.color: ${p.selectionText}

    osd.border.width: 1
    osd.border.color: ${p.unfocused}
    osd.bg: Flat Solid
    osd.bg.color: ${p.surface}
    osd.label.bg: ParentRelative
    osd.label.text.color: ${p.text}
    osd.label.text.font: shadow=n
    osd.hilight.bg: Flat Solid
    osd.hilight.bg.color: ${p.focused}
    osd.unhilight.bg: Flat Solid
    osd.unhilight.bg.color: ${p.separator}
    osd.button.unpressed.bg: Flat Solid
    osd.button.unpressed.bg.color: ${p.surface}
    osd.button.unpressed.text.color: ${p.text}
    osd.button.focused.bg: Flat Solid
    osd.button.focused.bg.color: ${p.selection}
    osd.button.focused.text.color: ${p.selectionText}
    osd.button.focused.box.color: ${p.focused}
    osd.button.pressed.bg: Flat Solid
    osd.button.pressed.bg.color: ${p.focused}
    osd.button.pressed.text.color: ${p.background}
    osd.button.pressed.box.color: ${p.focused}
  '';

  # Metacity theme format 1 as read by Marco. Every frame style must provide
  # close/maximize/minimize/menu buttons in normal, prelight and pressed
  # states, and every style set the normal/maximized/shaded combinations.
  metacityTheme =
    name: label: p:
    let
      glyph = {
        close = color: ''
          <line color="${color}" x1="width / 2 - 4" y1="height / 2 - 4" x2="width / 2 + 3" y2="height / 2 + 3" width="2"/>
          <line color="${color}" x1="width / 2 + 3" y1="height / 2 - 4" x2="width / 2 - 4" y2="height / 2 + 3" width="2"/>
        '';
        maximize = color: ''
          <rectangle color="${color}" x="width / 2 - 4" y="height / 2 - 4" width="7" height="7" filled="false"/>
          <line color="${color}" x1="width / 2 - 4" y1="height / 2 - 3" x2="width / 2 + 3" y2="height / 2 - 3"/>
        '';
        minimize = color: ''
          <line color="${color}" x1="width / 2 - 4" y1="height / 2 + 3" x2="width / 2 + 3" y2="height / 2 + 3" width="2"/>
        '';
        menu = color: ''
          <line color="${color}" x1="width / 2 - 4" y1="height / 2 - 3" x2="width / 2 + 3" y2="height / 2 - 3"/>
          <line color="${color}" x1="width / 2 - 4" y1="height / 2" x2="width / 2 + 3" y2="height / 2"/>
          <line color="${color}" x1="width / 2 - 4" y1="height / 2 + 3" x2="width / 2 + 3" y2="height / 2 + 3"/>
        '';
      };
      buttons = builtins.attrNames glyph;
      states = {
        normal = focused: {
          bg = null;
          fg = if focused then p.text else p.muted;
        };
        prelight = _: {
          bg = p.selection;
          fg = p.selectionText;
        };
        pressed = _: {
          bg = p.focused;
          fg = p.background;
        };
      };
      focusName = f: if f then "focused" else "unfocused";
      opsName =
        button: state: focused:
        "button_${button}_${state}_${focusName focused}";
      buttonOps =
        button: state: focused:
        let
          s = states.${state} focused;
        in
        ''
          <draw_ops name="${opsName button state focused}">
          ${lib.optionalString (
            s.bg != null
          ) ''<rectangle color="${s.bg}" x="0" y="0" width="width" height="height" filled="true"/>''}
          ${glyph.${button} s.fg}</draw_ops>
        '';
      allButtonOps = lib.concatMapStrings (
        b:
        lib.concatMapStrings (s: buttonOps b s true + buttonOps b s false) (builtins.attrNames states)
      ) buttons;
      buttonLines =
        focused:
        lib.concatMapStrings (
          b:
          lib.concatMapStrings (s: ''
            <button function="${b}" state="${s}" draw_ops="${opsName b s focused}"/>
          '') (builtins.attrNames states)
        ) buttons;
      frameStyle =
        styleName: geometry: focused: withBorder:
        ''
          <frame_style name="${styleName}" geometry="${geometry}">
            <piece position="entire_background" draw_ops="background"/>
            <piece position="titlebar" draw_ops="titlebar_separator"/>
            <piece position="title" draw_ops="title_${focusName focused}"/>
            ${lib.optionalString withBorder ''<piece position="overlay" draw_ops="border_${focusName focused}"/>''}
          ${buttonLines focused}</frame_style>
        '';
      styleSet = setName: prefix: ''
        <frame_style_set name="${setName}">
          ${lib.concatMapStrings (
            resize:
            lib.concatMapStrings (focus: ''
              <frame focus="${focus}" state="normal" resize="${resize}" style="${prefix}_${
                if focus == "yes" then "focused" else "unfocused"
              }"/>
            '') [ "yes" "no" ]
          ) [ "both" "none" "vertical" "horizontal" ]}
          <frame focus="yes" state="maximized" style="${prefix}_max_focused"/>
          <frame focus="no" state="maximized" style="${prefix}_max_unfocused"/>
          <frame focus="yes" state="shaded" style="${prefix}_focused"/>
          <frame focus="no" state="shaded" style="${prefix}_unfocused"/>
          <frame focus="yes" state="maximized_and_shaded" style="${prefix}_max_focused"/>
          <frame focus="no" state="maximized_and_shaded" style="${prefix}_max_unfocused"/>
        </frame_style_set>
      '';
    in
    ''
      <?xml version="1.0"?>
      <metacity_theme>
      <info>
        <name>${name}</name>
        <author>Rot</author>
        <copyright>Rot contributors, CC-BY-SA-4.0</copyright>
        <date>2026</date>
        <description>${label}: thin borders, flat title bars, generated from the Rot palette.</description>
      </info>

      <frame_geometry name="normal" rounded_top_left="false" rounded_top_right="false" rounded_bottom_left="false" rounded_bottom_right="false">
        <distance name="left_width" value="1"/>
        <distance name="right_width" value="1"/>
        <distance name="bottom_height" value="1"/>
        <distance name="left_titlebar_edge" value="6"/>
        <distance name="right_titlebar_edge" value="2"/>
        <distance name="button_width" value="20"/>
        <distance name="button_height" value="20"/>
        <distance name="title_vertical_pad" value="2"/>
        <border name="title_border" left="2" right="2" top="2" bottom="2"/>
        <border name="button_border" left="0" right="0" top="1" bottom="1"/>
      </frame_geometry>
      <frame_geometry name="maximized" parent="normal">
        <distance name="left_width" value="0"/>
        <distance name="right_width" value="0"/>
        <distance name="bottom_height" value="0"/>
      </frame_geometry>
      <frame_geometry name="border" parent="normal" has_title="false"/>

      <draw_ops name="background">
        <rectangle color="${p.background}" x="0" y="0" width="width" height="height" filled="true"/>
      </draw_ops>
      <draw_ops name="titlebar_separator">
        <line color="${p.separator}" x1="0" y1="height - 1" x2="width" y2="height - 1"/>
      </draw_ops>
      <draw_ops name="title_focused">
        <title color="${p.text}" x="0" y="((height - title_height) / 2) `max` 0"/>
      </draw_ops>
      <draw_ops name="title_unfocused">
        <title color="${p.muted}" x="0" y="((height - title_height) / 2) `max` 0"/>
      </draw_ops>
      <draw_ops name="border_focused">
        <rectangle color="${p.focused}" x="0" y="0" width="width - 1" height="height - 1" filled="false"/>
      </draw_ops>
      <draw_ops name="border_unfocused">
        <rectangle color="${p.unfocused}" x="0" y="0" width="width - 1" height="height - 1" filled="false"/>
      </draw_ops>
      ${allButtonOps}
      ${frameStyle "normal_focused" "normal" true true}
      ${frameStyle "normal_unfocused" "normal" false true}
      ${frameStyle "normal_max_focused" "maximized" true false}
      ${frameStyle "normal_max_unfocused" "maximized" false false}
      ${frameStyle "border_focused" "border" true true}
      ${frameStyle "border_unfocused" "border" false true}
      ${frameStyle "border_max_focused" "border" true true}
      ${frameStyle "border_max_unfocused" "border" false true}

      ${styleSet "normal" "normal"}
      ${styleSet "border" "border"}

      <window type="normal" style_set="normal"/>
      <window type="dialog" style_set="normal"/>
      <window type="modal_dialog" style_set="normal"/>
      <window type="menu" style_set="normal"/>
      <window type="utility" style_set="normal"/>
      <window type="border" style_set="border"/>
      </metacity_theme>
    '';

  # name -> file text, relative to $out/share/themes.
  textFiles = lib.listToAttrs (
    lib.concatMap (
      v:
      lib.concatMap (
        mode:
        let
          dark = mode == "dark";
          p = palette.${v.theme}.${mode};
          name = v.dir + lib.optionalString dark "-Dark";
          pDark = palette.${v.theme}.dark;
          files = {
            "index.theme" = indexTheme name v.label dark;
            "gtk-3.0/gtk.css" = gtk3Css p dark;
            # GTK loads gtk-dark.css when an application prefers a dark theme.
            "gtk-3.0/gtk-dark.css" = gtk3Css pDark true;
            "gtk-4.0/gtk.css" = gtk4Css p dark;
            "gtk-4.0/gtk-dark.css" = gtk4Css pDark true;
            "openbox-3/themerc" = openboxThemerc p;
            "metacity-1/metacity-theme-1.xml" = metacityTheme name v.label p;
          };
        in
        lib.mapAttrsToList (f: text: lib.nameValuePair "${name}/${f}" text) files
      ) [ "dark" "light" ]
    ) variants
  );

  # Per theme directory: the palette JSON for the xfwm4 generator.
  xfwmInputs = lib.concatMap (
    v:
    map (mode: {
      name = v.dir + lib.optionalString (mode == "dark") "-Dark";
      json = builtins.toJSON palette.${v.theme}.${mode};
    }) [ "dark" "light" ]
  ) variants;
in
stdenvNoCC.mkDerivation {
  pname = "rot-gtk-theme";
  version = "1";

  dontUnpack = true;
  nativeBuildInputs = [ python3 ];

  installPhase = ''
    runHook preInstall

    themes=$out/share/themes
    mkdir -p "$themes"

    ${lib.concatStrings (
      lib.mapAttrsToList (path: text: ''
        mkdir -p "$(dirname "$themes/${path}")"
        cat > "$themes/${path}" <<'ROT_THEME_EOF'
        ${text}
        ROT_THEME_EOF
      '') textFiles
    )}

    ${lib.concatMapStrings (x: ''
      cat > xfwm-colors.json <<'ROT_THEME_EOF'
      ${x.json}
      ROT_THEME_EOF
      python3 ${./xfwm4-theme.py} "$themes/${x.name}/xfwm4" xfwm-colors.json
    '') xfwmInputs}

    # Every theme must reference an existing adw-gtk3 stylesheet.
    for css in "$themes"/*/gtk-*/gtk*.css; do
      target=$(sed -n 's|^@import url("file://\(.*\)");$|\1|p' "$css")
      if [ -z "$target" ] || [ ! -f "$target" ]; then
        echo "rot-gtk-theme: $css imports a missing adw-gtk3 stylesheet: '$target'" >&2
        exit 1
      fi
    done

    runHook postInstall
  '';

  meta = {
    description = "Rot Minimal and Rot Contrast GTK 3/4, Xfwm4, Openbox and Marco themes on adw-gtk3";
    license = lib.licenses.lgpl21Only;
    platforms = lib.platforms.linux;
  };
}
