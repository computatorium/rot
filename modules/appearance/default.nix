# Shared appearance for every Rot system.
#
# All systems, installer images included:
#   - assertions for rot.appearance (palette, accent, mode), and a warning
#     when the accent is hard to see on the palette's background;
#   - /etc/rot/palettes.json: every palette and named accent, for the
#     installer and `rot theme`;
#   - the Linux console palette of the `rot` theme (Rot's own palettes: a
#     grayscale ramp; base16 schemes: their terminal colours).
#
# Installed systems: /etc/rot/appearance.json and <generation>/rot/
# appearance.json, the resolved appearance (palette, accent and role colours
# per mode) that `rot theme` and `rot doctor` read.
#
# Graphical profiles (catalog preset lean or full), not installer images:
#   - fonts and fontconfig defaults;
#   - Adwaita/hicolor icon fallbacks, the cursor theme, Rot branding;
#   - for the `rot` theme only: Rot icon themes over Papirus, the Rot GTK
#     theme and Qt/KDE/LXQt colour schemes built for the palette and accent;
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
  inherit (themeLib) pal colors;

  appearance = {
    inherit (cfg.appearance)
      theme
      palette
      accent
      mode
      ;
  };
  problems = pal.problems appearance;
  look = themeLib.look appearance;

  graphical = desktop.preset != "console" && !cfg.installer.enable;
  rotTheme = cfg.appearance.theme != "native";
  mode = cfg.appearance.mode;
  dark = mode == "dark";

  n = themeLib.names look mode;
  fontTokens = if rotTheme then themeLib.roles look mode else pal.fontDefaults;
  uiFont = "${fontTokens.font} ${toString fontTokens.fontSize}";
  monoFont = "${fontTokens.monoFont} ${toString fontTokens.fontSize}";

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

  # Focused borders and the selection are non-text indicators: WCAG 2 asks
  # for 3:1 against the background.
  weakAccents = lib.filter (x: x.ratio < 3) (
    map (
      m:
      let
        r = look.roles m;
      in
      {
        inherit m;
        inherit (r) accent background;
        ratio = colors.contrast r.accent r.background;
      }
    ) look.modes
  );
  showRatio = x: "${toString (builtins.floor (x * 10 + 0.5) / 10.0)}:1";

  appearanceJson = pkgs.writeText "rot-appearance.json" (
    builtins.toJSON {
      inherit (look)
        theme
        palette
        accent
        mode
        modes
        ;
      variants = lib.optionalAttrs rotTheme (
        lib.genAttrs look.modes (m: {
          inherit (look.entry m) name scheme source;
          gnomeAccent = look.gnomeAccent m;
          roles = lib.filterAttrs (_: colors.isColor) (look.roles m);
        })
      );
    }
  );

  rotPackage = p: p.override { inherit appearance; };
in
{
  config = mkMerge [
    {
      assertions = map (message: {
        assertion = false;
        inherit message;
      }) problems;

      warnings = lib.optionals (problems == [ ] && rotTheme) (
        map (
          x:
          "rot.appearance.accent: ${x.accent} has a contrast of ${showRatio x.ratio} against the ${x.m} background ${x.background} of the ${cfg.appearance.palette} palette (3:1 is the minimum for borders and indicators); focused windows and selections will be hard to see."
        ) weakAccents
      );

      environment.etc."rot/palettes.json".text = pal.json;
    }

    (mkIf (rotTheme && problems == [ ]) {
      console.colors = mkDefault (look.console mode);
    })

    (mkIf (!cfg.installer.enable) {
      environment.etc."rot/appearance.json".source = appearanceJson;
      system.systemBuilderCommands = ''
        mkdir -p "$out/rot"
        ln -s ${appearanceJson} "$out/rot/appearance.json"
      '';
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
      # The Rot packs are only installed for the `rot` theme; `native` uses
      # the desktops' own themes and needs none of them.
      environment.systemPackages = [
        cfg.packages.rot-branding
        pkgs.adwaita-icon-theme
        pkgs.hicolor-icon-theme
      ]
      ++ lib.optionals rotTheme [
        cfg.packages.rot-icons
        (rotPackage cfg.packages.rot-gtk-theme)
        (rotPackage cfg.packages.rot-qt-colors)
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
              accent-color = look.gnomeAccent mode;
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
        "L %h/.local/state/rot/theme - - - - /etc/rot/theme/${mode}"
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
