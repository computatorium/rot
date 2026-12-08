# Shared appearance for every Rot system.
#
# All profiles, the console profile and installer images included:
#   - the Linux console palette for the Rot presets (a grayscale ramp).
#
# Graphical profiles (catalog preset lean or full), not installer images:
#   - fonts and fontconfig defaults;
#   - Adwaita/hicolor icon fallbacks, the cursor theme, Rot branding;
#   - for the Rot presets only: Rot icon themes over Papirus, Rot GTK themes
#     and Qt/KDE/LXQt colour schemes;
#   - system dconf defaults for org.gnome.desktop.interface (one database
#     appended after any database a desktop profile adds, so the profile's
#     values win), and /etc/xdg/gtk-{3,4}.0/settings.ini for sessions with no
#     settings daemon;
#   - Qt follows GTK (the gtk3 platform theme) outside Plasma and LXQt, which
#     have their own platform themes;
#   - the user's active theme link ~/.local/state/rot/theme, created once per
#     user at user-manager start and retargeted by `rot theme`.
#
# Everything a desktop profile may want to change is a default (mkDefault, or
# a dconf database with lower precedence), so profiles override it with plain
# definitions. The theme trees under /etc/rot/theme and the apply program are
# provided by the desktop profiles (modules/desktops).
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib)
    mkDefault
    mkIf
    mkMerge
    optionalAttrs
    ;

  cfg = config.rot;
  catalog = import ../../catalog.nix;
  desktop = catalog.desktops.${cfg.desktop};
  themeLib = import ../../themes/lib.nix { inherit lib pkgs; };

  graphical = desktop.preset != "console" && !cfg.installer.enable;
  rotTheme = cfg.appearance.theme != "native";

  n = themeLib.names cfg.appearance.theme cfg.appearance.mode;
  # Fonts are shared by every preset; rot-minimal carries the font tokens.
  fontTokens = themeLib.palette.rot-minimal.${cfg.appearance.mode};
  uiFont = "${fontTokens.font} ${toString fontTokens.fontSize}";
  monoFont = "${fontTokens.monoFont} ${toString fontTokens.fontSize}";

  # Linux console palette: a luminance-ordered gray ramp instead of colours,
  # for both modes (console programs assume a dark background). Index order
  # is the VGA order: black, red, green, yellow, blue, magenta, cyan, white,
  # then the bright variants. Hues stay distinguishable by brightness and
  # programs keep their text attributes (bold, reverse, underline).
  consolePalette = [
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

  dark = cfg.appearance.mode == "dark";

  # Same keys for GTK 3 and GTK 4.
  gtkSettings = lib.generators.toINI { } {
    Settings = {
      gtk-theme-name = n.gtkTheme;
      gtk-icon-theme-name = n.iconTheme;
      gtk-cursor-theme-name = n.cursorTheme;
      gtk-cursor-theme-size = n.cursorSize;
      gtk-application-prefer-dark-theme = dark;
    }
    // optionalAttrs rotTheme {
      gtk-font-name = uiFont;
    };
  };

  # Plasma and LXQt ship their own Qt platform theme, selected by their sessions.
  qtFollowsGtk = !(builtins.elem cfg.desktop [
    "plasma"
    "lxqt"
  ]);
in
{
  config = mkMerge [
    (mkIf rotTheme {
      console.colors = mkDefault consolePalette;
    })

    (mkIf graphical {
      fonts = {
        packages = with pkgs; [
          inter
          jetbrains-mono
          dejavu_fonts
          noto-fonts-color-emoji
        ];
        fontconfig.defaultFonts = {
          sansSerif = mkDefault [
            fontTokens.font
            "DejaVu Sans"
          ];
          serif = mkDefault [ "DejaVu Serif" ];
          monospace = mkDefault [
            fontTokens.monoFont
            "DejaVu Sans Mono"
          ];
          emoji = mkDefault [ "Noto Color Emoji" ];
        };
      };

      # Papirus comes with rot-icons (propagated), so it is not listed here.
      # The Rot packs are only installed for the Rot presets; `native` uses
      # the desktops' own themes and needs none of them.
      environment.systemPackages = [
        cfg.packages.rot-branding
        pkgs.adwaita-icon-theme
        pkgs.hicolor-icon-theme
      ]
      ++ lib.optionals rotTheme [
        cfg.packages.rot-icons
        cfg.packages.rot-gtk-theme
        cfg.packages.rot-qt-colors
      ];

      environment.pathsToLink = [
        "/share/color-schemes"
        "/share/qt5ct"
        "/share/qt6ct"
        "/share/lxqt"
        "/share/rot"
      ];

      # Prebuilt icon caches for the system profile's themes.
      gtk.iconCache.enable = mkDefault true;

      # Applications that know no cursor theme fall back to Adwaita.
      xdg.icons.fallbackCursorThemes = mkDefault [ n.cursorTheme ];

      environment.variables = {
        XCURSOR_THEME = mkDefault n.cursorTheme;
        XCURSOR_SIZE = mkDefault (toString n.cursorSize);
      };

      programs.dconf = {
        enable = mkDefault true;
        # Appended so that databases added by desktop profiles (listed
        # first, therefore higher precedence) override these defaults.
        profiles.user.databases = lib.mkAfter [
          {
            settings."org/gnome/desktop/interface" = {
              gtk-theme = n.gtkTheme;
              icon-theme = n.iconTheme;
              cursor-theme = n.cursorTheme;
              cursor-size = lib.gvariant.mkInt32 n.cursorSize;
              color-scheme = n.colorScheme;
            }
            // optionalAttrs rotTheme {
              accent-color = "slate";
              font-name = uiFont;
              document-font-name = uiFont;
              monospace-font-name = monoFont;
            };
          }
        ];
      };

      environment.etc = {
        "xdg/gtk-3.0/settings.ini".text = mkDefault gtkSettings;
        "xdg/gtk-4.0/settings.ini".text = mkDefault gtkSettings;
      };

      # The user's active theme link. `L` never replaces an existing link,
      # so `rot theme` keeps the user's choice across boots; the `d` lines
      # only create missing parents and change nothing that exists.
      systemd.user.tmpfiles.rules = [
        "d %h/.local/state - - - -"
        "d %h/.local/state/rot - - - -"
        "L %h/.local/state/rot/theme - - - - /etc/rot/theme/${cfg.appearance.mode}"
      ];
    })

    (mkIf (graphical && qtFollowsGtk) {
      # Qt plugins from the system profile, and the GTK3 platform theme
      # (built into qtbase for Qt 5 and Qt 6): Qt applications take their
      # palette, icon theme and fonts from the GTK settings above, and Qt 6
      # follows changes at runtime. A desktop that sets `qt.platformTheme`
      # overrides this.
      qt.enable = mkDefault true;
      environment.variables.QT_QPA_PLATFORMTHEME = mkDefault "gtk3";
    })
  ];
}
