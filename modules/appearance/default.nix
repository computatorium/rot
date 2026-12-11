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
#   - the fonts of rot.appearance.fonts (themes/fonts.nix), fallback fonts
#     for the configured languages, fontconfig defaults and rendering;
#   - the toolkit matrix (themes/toolkits.nix): its row for the desktop
#     decides the Qt platform theme and the cursor, and the assertions below
#     keep every row complete and every toolkit set by one mechanism;
#   - Adwaita/hicolor icon fallbacks, the cursor theme, Rot branding;
#   - for the `rot` theme only: Rot icon themes over Papirus, the Rot GTK
#     theme and Qt/KDE/LXQt colour schemes built for the palette and accent;
#   - system dconf defaults for org.gnome.desktop.interface (one database
#     appended after any database a desktop profile adds, so the profile's
#     values win), and /etc/xdg/gtk-{3,4}.0/settings.ini for sessions with no
#     settings daemon;
#   - Qt follows GTK (the gtk3 platform theme) where the matrix says so; Plasma
#     and LXQt use their own platform themes;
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
    mkBefore
    mkDefault
    mkIf
    mkMerge
    optionalAttrs
    ;

  cfg = config.rot;
  catalog = import ../../catalog.nix;
  desktop = catalog.desktops.${cfg.desktop};
  toolkits = import ../../themes/toolkits.nix;
  row = toolkits.desktops.${cfg.desktop};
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
  problems = pal.problems cfg.appearance;
  look = themeLib.look cfg.appearance;

  graphical = desktop.preset != "console" && !cfg.installer.enable;
  rotTheme = cfg.appearance.theme != "native";
  mode = cfg.appearance.mode;
  dark = mode == "dark";

  n = themeLib.names look mode // {
    cursorTheme = row.cursor;
  };
  inherit (look) fonts;
  uiFont = "${fonts.font} ${toString fonts.fontSize}";
  monoFont = "${fonts.monoFont} ${toString fonts.fontSize}";

  fontPackage = attr: lib.getAttrFromPath (lib.splitString "." attr) pkgs;
  chosen = [
    fonts.font
    fonts.monoFont
    fonts.serifFont
  ];
  fallback = f: lib.optional (!builtins.elem f chosen) f;

  # Languages of the configured locales ("de_DE.UTF-8" -> "de").
  locales = [
    config.i18n.defaultLocale
  ]
  ++ builtins.attrValues config.i18n.extraLocaleSettings
  ++ lib.optionals (builtins.isList config.i18n.extraLocales) config.i18n.extraLocales;
  languages = lib.unique (
    map (l: builtins.head (builtins.match "([a-z]+).*" l)) (
      lib.filter (l: builtins.match "[a-z]+.*" l != null) locales
    )
  );
  # Written in scripts beyond Latin, Greek and Cyrillic that DejaVu covers
  # poorly or not at all; Noto has them all.
  otherScripts = [
    "am"
    "ar"
    "as"
    "bn"
    "bo"
    "brx"
    "ckb"
    "dv"
    "dz"
    "fa"
    "gu"
    "he"
    "hi"
    "iu"
    "km"
    "kn"
    "kok"
    "ks"
    "lo"
    "mai"
    "ml"
    "mni"
    "mr"
    "my"
    "ne"
    "or"
    "pa"
    "ps"
    "sa"
    "sat"
    "sd"
    "si"
    "ta"
    "te"
    "th"
    "ti"
    "ug"
    "ur"
    "yi"
  ];
  cjk = [
    "ja"
    "ko"
    "zh"
    "yue"
  ];
  wants = langs: lib.any (l: builtins.elem l langs) languages;
  inherit (cfg.appearance.fonts) coverage;
  withNoto = coverage == "full" || (coverage == "auto" && (wants otherScripts || wants cjk));
  withCjk = coverage == "full" || (coverage == "auto" && wants cjk);
  # The catalog's Noto entries name the Latin/Greek/Cyrillic subset; full
  # Noto, when the coverage asks for it, contains the same families.
  notoPackage = if withNoto then pkgs.noto-fonts else pkgs.noto-fonts-lgc-plus;
  catalogPackages = map fontPackage (
    lib.filter (p: !(withNoto && p == "noto-fonts-lgc-plus")) fonts.packages
  );
  rendering = themeLib.fontRendering cfg.hardware.internalDisplay;
  # Han characters differ by region; prefer the region of the locales.
  cjkRegion =
    if wants [ "ja" ] then
      "JP"
    else if wants [ "ko" ] then
      "KR"
    else if lib.any (l: builtins.match "(zh_(TW|HK|MO)|yue).*" l != null) locales then
      "TC"
    else
      "SC";

  # Mechanisms that would fight the matrix row: assertions for Rot's own
  # wiring, warnings for choices a configuration may make on purpose.
  qtVar = config.environment.variables.QT_QPA_PLATFORMTHEME or null;
  qtSessionVar = config.environment.sessionVariables.QT_QPA_PLATFORMTHEME or null;
  gtkThemeSet =
    config.environment.variables ? GTK_THEME || config.environment.sessionVariables ? GTK_THEME;

  # Same keys for GTK 3 and GTK 4.
  gtkSettings = lib.generators.toINI { } {
    Settings = {
      gtk-theme-name = n.gtkTheme;
      gtk-icon-theme-name = n.iconTheme;
      gtk-cursor-theme-name = n.cursorTheme;
      gtk-cursor-theme-size = n.cursorSize;
      gtk-application-prefer-dark-theme = dark;
      gtk-font-name = uiFont;
    };
  };

  # Plasma and LXQt ship their own Qt platform theme, selected by their sessions.
  qtFollowsGtk = row.qt == "gtk3";

  # Every catalog desktop has a complete row, in the row vocabularies.
  rowProblems = lib.concatLists (
    lib.mapAttrsToList (
      id: _:
      let
        r = toolkits.desktops.${id} or null;
        keys = [
          "gtk3"
          "gtk4"
          "libadwaita"
          "accent"
          "qt"
          "cursor"
          "cursorVia"
          "icons"
          "fonts"
          "terminal"
          "fontSize"
        ];
        v = toolkits.vocabulary;
        bad = k: allowed: !(builtins.elem r.${k} allowed);
      in
      if r == null then
        [ "themes/toolkits.nix has no row for the desktop ${id}" ]
      else
        map (k: "themes/toolkits.nix ${id}: missing ${k}") (lib.filter (k: !(r ? ${k})) keys)
        ++ lib.optional (
          r ? libadwaita && bad "libadwaita" v.libadwaita
        ) "themes/toolkits.nix ${id}: libadwaita = ${r.libadwaita} is not one of ${toString v.libadwaita}"
        ++ lib.optional (
          r ? accent && bad "accent" v.accent
        ) "themes/toolkits.nix ${id}: accent = ${r.accent} is not one of ${toString v.accent}"
        ++ lib.optional (
          r ? qt && bad "qt" v.qt
        ) "themes/toolkits.nix ${id}: qt = ${r.qt} is not one of ${toString v.qt}"
        ++ lib.optional (
          r ? terminal && !(builtins.elem (r.terminal.colors or null) v.terminalColors)
        ) "themes/toolkits.nix ${id}: terminal.colors must be one of ${toString v.terminalColors}"
        ++ lib.optional (
          r ? fontSize && !(builtins.isInt r.fontSize)
        ) "themes/toolkits.nix ${id}: fontSize must be an integer"
        ++ lib.optional (
          r ? qt && (catalog.desktops.${id}.preset == "console") != (r.qt == "none")
        ) "themes/toolkits.nix ${id}: qt = none exactly for the console profile"
    ) catalog.desktops
  );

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
      fonts = fonts.ids // {
        size = fonts.fontSize;
        inherit coverage;
        families = {
          ui = fonts.font;
          monospace = fonts.monoFont;
          serif = fonts.serifFont;
          emoji = fonts.emojiFont;
        };
      };
      toolkits = removeAttrs row [ "fontSize" ];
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
      assertions =
        map (message: {
          assertion = false;
          inherit message;
        }) (problems ++ rowProblems)
        ++ [
          {
            assertion = qtVar == null || qtSessionVar == null || qtVar == qtSessionVar;
            message = "QT_QPA_PLATFORMTHEME is set twice with different values: environment.variables has ${builtins.toJSON qtVar}, environment.sessionVariables ${builtins.toJSON qtSessionVar}. Set it in one place (or set qt.platformTheme).";
          }
          {
            assertion =
              row.qt != "gtk3"
              -> !(builtins.elem "gtk3" [
                qtVar
                qtSessionVar
              ]);
            message = "rot.desktop = \"${cfg.desktop}\" brings its own Qt platform theme (${row.qt}); QT_QPA_PLATFORMTHEME = gtk3 would replace it in every Qt application.";
          }
        ];

      warnings =
        lib.optionals (problems == [ ] && rotTheme) (
          map (
            x:
            "rot.appearance.accent: ${x.accent} has a contrast of ${showRatio x.ratio} against the ${x.m} background ${x.background} of the ${cfg.appearance.palette} palette (3:1 is the minimum for borders and indicators); focused windows and selections will be hard to see."
          ) weakAccents
        )
        ++
          lib.optional (graphical && gtkThemeSet)
            "GTK_THEME is set: it forces one stylesheet on every GTK application, libadwaita applications draw it incorrectly, and dark/light switching stops working. Remove it; Rot sets the GTK theme through ${row.gtk3}."
        ++
          lib.optional (graphical && row.qt != "gtk3" && config.qt.platformTheme != null)
            "qt.platformTheme = \"${config.qt.platformTheme}\" replaces the ${desktop.name} Qt integration (${row.qt}); Qt applications stop following the desktop's colours, fonts and dark/light switching."
        ++
          lib.optional (graphical && row.qt != "gtk3" && config.qt.style != null)
            "qt.style = \"${config.qt.style}\" overrides the ${desktop.name} widget style in every Qt application (QT_STYLE_OVERRIDE); the desktop's own style settings stop applying.";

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
      # The chosen families first, then DejaVu (Latin, Greek, Cyrillic,
      # Arabic, Hebrew, Armenian, Georgian and symbols), then Noto for the
      # other scripts when the coverage asks for it.
      # The chosen families lead each list (mkBefore, ahead of what a
      # desktop module adds, such as Plasma's Noto Sans and Hack); further
      # definitions append fallbacks, lib.mkForce replaces the list.
      fonts = {
        # Upstream's graphical default (services.graphical-desktop) installs
        # about 170 MiB of fonts, CJK serif and Unifont included; the
        # coverage setting adds only what the configured languages need.
        # 900 beats that mkDefault and yields to a plain definition.
        enableDefaultPackages = lib.mkOverride 900 false;
        packages =
          catalogPackages
          ++ [ pkgs.dejavu_fonts ]
          ++ lib.optional withNoto notoPackage
          ++ lib.optional withCjk pkgs.noto-fonts-cjk-sans;
        fontconfig = {
          defaultFonts = {
            sansSerif = mkBefore (
              [ fonts.font ]
              ++ fallback "DejaVu Sans"
              ++ lib.optionals withNoto (fallback "Noto Sans")
              ++ lib.optional withCjk "Noto Sans CJK ${cjkRegion}"
            );
            serif = mkBefore (
              [ fonts.serifFont ]
              ++ fallback "DejaVu Serif"
              ++ lib.optionals withNoto (fallback "Noto Serif")
              ++ lib.optional withCjk "Noto Sans CJK ${cjkRegion}"
            );
            monospace = mkBefore (
              [ fonts.monoFont ]
              ++ fallback "DejaVu Sans Mono"
              ++ lib.optional withCjk "Noto Sans Mono CJK ${cjkRegion}"
            );
            emoji = mkBefore [ fonts.emojiFont ];
          };
          # themes/lib.nix fontRendering: grayscale antialiasing; slight
          # hinting, or none on a HiDPI built-in panel. A known RGB LCD can
          # set fonts.fontconfig.subpixel.rgba itself.
          antialias = mkDefault true;
          hinting = {
            enable = mkDefault (!rendering.hidpi);
            style = mkDefault rendering.hinting;
            autohint = mkDefault false;
          };
          subpixel.rgba = mkDefault "none";
        };
      };

      # Plasma's Noto follows the coverage too (upstream: all of Noto).
      services.desktopManager.plasma6.notoPackage = mkDefault notoPackage;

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
        "/share/konsole"
        "/share/qterminal"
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
              font-name = uiFont;
              document-font-name = uiFont;
              monospace-font-name = monoFont;
              font-antialiasing = rendering.antialias;
              font-hinting = rendering.hinting;
            }
            // optionalAttrs rotTheme {
              accent-color = look.gnomeAccent mode;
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
