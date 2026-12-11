# MATE: the upstream MATE module on X11 with LightDM (GTK greeter) and the
# native MATE applications.
#
# Portals: the MATE module ships mate-portals.conf (GTK for everything,
# gnome-keyring for Secret, selected through xdg.portal.configPackages) and
# enables gnome-keyring, but enables neither the portal service nor the GTK
# backend. Both are enabled here.
#
# Appearance adapter. MATE's settings system is GSettings/dconf; Rot writes
# system-mode dconf defaults and applies the same keys live:
#
#   org.mate.interface     gtk-theme, icon-theme, fonts
#   org.mate.Marco.general theme (Rot themes ship metacity-1 for Marco)
#   org.mate.background    plain colour from the palette
#   org.mate.terminal.profile (the default profile, relocatable)
#                          MATE Terminal: ANSI colours, text and background
#                          from the palette (MATE Terminal has no cursor or
#                          selection colour settings)
#
# Fonts follow rot.appearance.fonts with either theme and font rendering
# follows the display (org.mate.font-rendering, themes/lib.nix
# fontRendering), as system defaults only: a font chosen in MATE's
# Appearance survives mode switches. MATE Terminal uses the monospace font
# through its use-system-font default.
#
# plus the shared org.gnome.desktop.interface keys (GTK 4 / libadwaita
# applications and the GTK portal's color-scheme). `native` uses MATE's own
# themes: Menta (light) and BlackMATE (dark), with their icon themes.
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

  excluded = config.environment.mate.excludePackages;

  setting =
    schema: path: key: value:
    full.gsetting {
      inherit
        schema
        path
        key
        value
        ;
    };
  interface = setting "org.mate.interface" "/org/mate/desktop/interface/";
  marcoGeneral = setting "org.mate.Marco.general" "/org/mate/marco/general/";
  background = setting "org.mate.background" "/org/mate/desktop/background/";
  terminal =
    key: value:
    full.gsetting {
      schema = "org.mate.terminal.profile";
      path = "/org/mate/terminal/profiles/default/";
      relocatable = true;
      inherit key value;
    };

  rendering = setting "org.mate.font-rendering" "/org/mate/desktop/font-rendering/";

  fontDefaults =
    let
      f = full.look.fonts;
      size = toString f.fontSize;
      font = "${full.checkName "font" f.font} ${size}";
      r = full.themeLib.fontRendering cfg.hardware.internalDisplay;
    in
    [
      (interface "font-name" font)
      (interface "document-font-name" font)
      (interface "monospace-font-name" "${full.checkName "monospace font" f.monoFont} ${size}")
      (rendering "antialiasing" r.antialias)
      (rendering "hinting" r.hinting)
    ];

  terminalColors =
    mode:
    let
      t = full.tokens mode;
    in
    [
      (terminal "use-theme-colors" false)
      (terminal "foreground-color" t.text)
      (terminal "background-color" t.background)
      (terminal "bold-color-same-as-fg" true)
      (terminal "palette" (lib.concatMapStringsSep ":" (i: t."ansi${toString i}") (lib.range 0 15)))
    ];

  settings =
    mode:
    let
      dark = mode == "dark";
      n = full.names mode;
      p = full.palette mode;
    in
    if isNative then
      [
        (interface "gtk-theme" (if dark then "BlackMATE" else "Menta"))
        (interface "icon-theme" (if dark then "mate" else "menta"))
        (marcoGeneral "theme" (if dark then "BlackMATE" else "Menta"))
        (background "picture-filename" null)
        (background "primary-color" null)
        (background "color-shading-type" null)
        (terminal "use-theme-colors" null)
        (terminal "foreground-color" null)
        (terminal "background-color" null)
        (terminal "bold-color-same-as-fg" null)
        (terminal "palette" null)
      ]
    else
      [
        (interface "gtk-theme" (full.checkName "GTK theme" n.gtkTheme))
        (interface "icon-theme" (full.checkName "icon theme" n.iconTheme))
        (marcoGeneral "theme" n.gtkTheme)
        (background "picture-filename" "")
        (background "primary-color" p.background)
        (background "color-shading-type" "solid")
      ]
      ++ terminalColors mode;

  tree = full.mkTree {
    name = "mate-${theme}";
    inherit settings;
    schemaPackages = [
      pkgs.mate-desktop
      pkgs.mate-settings-daemon
      pkgs.marco
      pkgs.mate-terminal
    ];
  };
in
{
  config = lib.mkIf (cfg.desktop == "mate") (
    lib.mkMerge [
      {
        services.xserver.enable = true;
        services.xserver.desktopManager.mate.enable = true;
        services.xserver.displayManager.lightdm.enable = lib.mkDefault true;
        services.displayManager.defaultSession = lib.mkDefault "mate";

        xdg.portal = {
          enable = true;
          extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
        };

        assertions = full.protectedAssertions {
          option = "environment.mate.excludePackages";
          inherit excluded;
          packages = [
            pkgs.marco
            pkgs.mate-control-center
            pkgs.mate-panel-with-applets
            pkgs.mate-session-manager
            pkgs.mate-settings-daemon
            pkgs.mate-terminal
          ];
        };

        programs.dconf.profiles.user.databases = lib.mkBefore [
          (full.dconfDatabase (settings systemMode ++ fontDefaults))
        ];

        environment.etc."rot/theme".source = tree;

        rot.session.themeApply = full.mkApply {
          name = "mate";
          label = "MATE";
          desktopNames = [ "MATE" ];
          inherit tree;
          gnomeInterface = true;
        };
      }
    ]
  );
}
