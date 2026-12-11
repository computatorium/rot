# Xfce: the upstream Xfce module on X11 with LightDM (GTK greeter), Xfce's
# own portals (GTK + XApp, keyring Secret) and the native Xfce applications.
#
# Appearance adapter. Xfce's settings system is xfconf. xfconfd merges the
# channel files of every XDG config directory key by key, with /etc/xdg in
# front of the packages' own defaults, so Rot ships partial system channel
# files in /etc/xdg/xfce4/xfconf/xfce-perchannel-xml for the system mode:
#
#   xsettings  /Net/ThemeName, /Net/IconThemeName (published by xfsettingsd)
#   xfwm4      /general/theme (Rot themes ship xfwm4/themerc)
#
# and, with either theme, the fonts of rot.appearance.fonts (/Gtk/FontName,
# /Gtk/MonospaceFontName, xfwm4 /general/title_font) and the font rendering
# of the display (/Xft/*, themes/lib.nix fontRendering). These are system
# defaults only, so a font chosen in Xfce's Appearance survives mode
# switches.
#
# /etc/rot/theme-apply sets the same properties with xfconf-query (live in
# xfsettingsd and xfwm4), the XApp portal's color-scheme (Xfce routes the
# portal Settings interface to XApp) and the shared org.gnome.desktop.interface
# keys. `native` uses Xfce's own values: Adwaita / Adwaita-dark, the Adwaita
# icons and xfwm4's Default theme.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;
  full = import ./full-desktop-lib.nix { inherit config lib pkgs; };
  inherit (full) theme isNative systemMode;

  excluded = config.environment.xfce.excludePackages;

  prop =
    channel: property: value:
    full.xfconf { inherit channel property value; };

  values =
    mode:
    let
      dark = mode == "dark";
      n = full.names mode;
    in
    if isNative then
      {
        gtkTheme = if dark then "Adwaita-dark" else "Adwaita";
        iconTheme = "Adwaita";
        wmTheme = "Default";
      }
    else
      {
        gtkTheme = full.checkName "GTK theme" n.gtkTheme;
        iconTheme = full.checkName "icon theme" n.iconTheme;
        wmTheme = n.gtkTheme;
      };

  # rot.appearance.fonts with either theme; window titles bold and one point
  # smaller, as in Xfwm's defaults.
  fontDefaults =
    let
      f = full.look.fonts;
      ui = full.checkName "font" f.font;
      r = full.themeLib.fontRendering cfg.hardware.internalDisplay;
      typed =
        channel: property: type: value:
        full.xfconf {
          inherit
            channel
            property
            type
            value
            ;
        };
    in
    [
      (prop "xsettings" "/Gtk/FontName" "${ui} ${toString f.fontSize}")
      (prop "xsettings" "/Gtk/MonospaceFontName"
        "${full.checkName "monospace font" f.monoFont} ${toString f.fontSize}"
      )
      (prop "xfwm4" "/general/title_font" "${ui} Bold ${toString (lib.max 6 (f.fontSize - 1))}")
      (typed "xsettings" "/Xft/Antialias" "int" "1")
      (typed "xsettings" "/Xft/Hinting" "int" (if r.hidpi then "0" else "1"))
      (prop "xsettings" "/Xft/HintStyle" r.xftHintStyle)
      (prop "xsettings" "/Xft/RGBA" "none")
    ];

  settings =
    mode:
    let
      v = values mode;
    in
    [
      (prop "xsettings" "/Net/ThemeName" v.gtkTheme)
      (prop "xsettings" "/Net/IconThemeName" v.iconTheme)
      (prop "xfwm4" "/general/theme" v.wmTheme)
      (full.gsetting {
        schema = "org.x.apps.portal";
        path = "/org/x/apps/portal/";
        key = "color-scheme";
        value = (full.names mode).colorScheme;
      })
    ]
    ++ lib.optionals (!isNative) (terminalColors mode);

  # xfce4-terminal (channel xfce4-terminal, its preference names with a
  # leading slash): ANSI colours from the palette, the accent as cursor.
  terminalColors =
    mode:
    let
      t = full.tokens mode;
      term =
        property: type: value:
        full.xfconf {
          channel = "xfce4-terminal";
          inherit property type value;
        };
    in
    [
      (term "/color-use-theme" "bool" "false")
      (term "/color-foreground" "string" t.text)
      (term "/color-background" "string" t.background)
      (term "/color-cursor-use-default" "bool" "false")
      (term "/color-cursor" "string" t.accent)
      (term "/color-cursor-foreground" "string" t.accentText)
      (term "/color-selection-use-default" "bool" "false")
      (term "/color-selection" "string" t.selectionText)
      (term "/color-selection-background" "string" t.selection)
      (term "/color-bold-use-default" "bool" "true")
      (term "/color-palette" "string" (
        lib.concatMapStringsSep ";" (i: t."ansi${toString i}") (lib.range 0 15)
      ))
    ];

  tree = full.mkTree {
    name = "xfce-${theme}";
    inherit settings;
    schemaPackages = [ pkgs.xapp ];
  };
in
{
  config = lib.mkIf (cfg.desktop == "xfce") (
    lib.mkMerge [
      {
        services.xserver.enable = true;
        services.xserver.desktopManager.xfce.enable = true;
        services.xserver.displayManager.lightdm.enable = lib.mkDefault true;
        services.displayManager.defaultSession = lib.mkDefault "xfce";

        assertions = full.protectedAssertions {
          option = "environment.xfce.excludePackages";
          inherit excluded;
          packages = with pkgs; [
            xfce4-panel
            xfce4-session
            xfce4-settings
            xfwm4
            xfce4-terminal
          ];
        };

        programs.dconf.profiles.user.databases = lib.mkBefore [
          (full.dconfDatabase (settings systemMode))
        ];

        environment.etc."rot/theme".source = tree;

        rot.session.themeApply = full.mkApply {
          name = "xfce";
          label = "Xfce";
          desktopNames = [ "XFCE" ];
          inherit tree;
          gnomeInterface = true;
          runtimeInputs = [ pkgs.xfconf ];
        };
      }

      {
        environment.etc = lib.mapAttrs' (
          channel: xml:
          lib.nameValuePair "xdg/xfce4/xfconf/xfce-perchannel-xml/${channel}.xml" { text = xml; }
        ) (full.xfconfChannels (settings systemMode ++ fontDefaults));
      }
    ]
  );
}
