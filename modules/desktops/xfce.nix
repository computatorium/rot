# Xfce: the upstream Xfce module on X11 with LightDM (GTK greeter), Xfce's
# own portals (GTK + XApp, keyring Secret) and the native Xfce applications.
#
# Appearance adapter. Xfce's settings system is xfconf. xfconfd merges the
# channel files of every XDG config directory key by key, with /etc/xdg in
# front of the packages' own defaults, so Rot ships partial system channel
# files in /etc/xdg/xfce4/xfconf/xfce-perchannel-xml for the system mode:
#
#   xsettings  /Net/ThemeName, /Net/IconThemeName, /Gtk/FontName,
#              /Gtk/MonospaceFontName       (published by xfsettingsd)
#   xfwm4      /general/theme (Rot themes ship xfwm4/themerc),
#              /general/title_font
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
      p = full.palette mode;
      size = toString p.fontSize;
    in
    if isNative then
      {
        gtkTheme = if dark then "Adwaita-dark" else "Adwaita";
        iconTheme = "Adwaita";
        font = "Sans 10";
        monoFont = "Monospace 10";
        wmTheme = "Default";
        titleFont = "Sans Bold 9";
      }
    else
      {
        gtkTheme = full.checkName "GTK theme" n.gtkTheme;
        iconTheme = full.checkName "icon theme" n.iconTheme;
        font = "${full.checkName "font" p.font} ${size}";
        monoFont = "${full.checkName "monospace font" p.monoFont} ${size}";
        wmTheme = n.gtkTheme;
        titleFont = "${p.font} Bold ${size}";
      };

  settings =
    mode:
    let
      v = values mode;
    in
    [
      (prop "xsettings" "/Net/ThemeName" v.gtkTheme)
      (prop "xsettings" "/Net/IconThemeName" v.iconTheme)
      (prop "xsettings" "/Gtk/FontName" v.font)
      (prop "xsettings" "/Gtk/MonospaceFontName" v.monoFont)
      (prop "xfwm4" "/general/theme" v.wmTheme)
      (prop "xfwm4" "/general/title_font" v.titleFont)
      (full.gsetting {
        schema = "org.x.apps.portal";
        path = "/org/x/apps/portal/";
        key = "color-scheme";
        value = (full.names mode).colorScheme;
      })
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
        services.xserver.displayManager.lightdm.enable = true;
        services.displayManager.defaultSession = "xfce";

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
        ) (full.xfconfChannels (settings systemMode));
      }
    ]
  );
}
