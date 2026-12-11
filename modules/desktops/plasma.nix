# KDE Plasma 6: the upstream Plasma module on Wayland with SDDM (Wayland
# greeter on KWin), KWallet, Plasma's own portals (KDE + GTK) and the native
# KDE applications. Konsole is the terminal. Discover is not installed.
#
# Appearance adapter. Plasma's supported unit of appearance is a Global
# Theme (Look-and-Feel package). At every login startplasma writes the
# selected package's defaults into ~/.config/kdedefaults, which sits in front
# of /etc/xdg in XDG_CONFIG_DIRS; a plain /etc/xdg/kdeglobals ColorScheme
# would therefore be ignored. The rot theme is two Look-and-Feel packages
# (dark and light, one for a one-variant palette) that keep Plasma's own
# components and change only the appearance:
#
#   widget style   Breeze (native)
#   colours        RotDark/RotLight from rot-qt-colors (palette and accent)
#   icons          Rot-Dark / Rot-Light
#   Plasma style   default (Breeze, follows the colour scheme)
#   decoration     Breeze (borderless by default; colours from the scheme)
#   wallpaper      "Rot": plain background colour, light and dark variants
#   cursor, splash Breeze (native)
#
# Everything missing from a Rot package (layouts, previews, lock screen)
# falls back to org.kde.breeze.desktop, so the desktop layout stays Plasma's.
# /etc/xdg/kdeglobals selects the package for the system mode and names the
# pair for Plasma's own light/dark switching. `native` selects Breeze /
# Breeze Dark. GTK applications follow through Plasma's kde-gtk-config
# (Breeze GTK recoloured from the active colour scheme), so no GTK settings
# are written here.
#
# Fonts: /etc/xdg/kdeglobals sets the interface, fixed, toolbar, menu,
# window-title and smallest readable fonts from rot.appearance.fonts with
# either theme (the Look-and-Feel packages set none, so these hold), and the
# Xft rendering that Plasma hands to XWayland applications from the display
# (themes/lib.nix fontRendering); Qt reads fontconfig.
#
# Konsole: rot-qt-colors ships the Rot Dark and Rot Light profiles (palette
# colours, accent cursor; the font is the kdeglobals fixed font), and
# /etc/xdg/konsolerc makes them the default and syncs them with Plasma's
# light/dark switching. `native` keeps Konsole's built-in Breeze profile.
#
# /etc/rot/theme-apply runs plasma-apply-lookandfeel for the mode's package.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;
  full = import ./full-desktop-lib.nix { inherit config lib pkgs; };
  inherit (full)
    theme
    isNative
    systemMode
    modes
    ;

  kde = pkgs.kdePackages;
  excluded = config.environment.plasma6.excludePackages;

  modeLabel = mode: if mode == "dark" then "Dark" else "Light";
  # A one-variant palette serves its one mode for both.
  modeOf = mode: if builtins.elem mode modes then mode else builtins.head modes;
  paletteName = (full.look.entry (builtins.head modes)).name;

  lookAndFeelId =
    mode:
    if isNative then
      (if mode == "dark" then "org.kde.breezedark.desktop" else "org.kde.breeze.desktop")
    else
      "org.rot.${modeOf mode}.desktop";

  wallpaperId = "Rot";

  inherit (full.look) fonts;
  # QFont::toString in Qt 5 form, which Qt 6 reads as well.
  qtFont =
    family: size: "${full.checkName "font" family},${toString size},-1,5,50,0,0,0,0,0";
  uiFont = qtFont fonts.font fonts.fontSize;
  rendering = full.themeLib.fontRendering cfg.hardware.internalDisplay;

  lookAndFeelMetadata =
    mode:
    builtins.toJSON {
      KPackageStructure = "Plasma/LookAndFeel";
      KPlugin = {
        Authors = [ { Name = "Rot"; } ];
        Category = "";
        Description = "Rot ${modeLabel mode}: the ${paletteName} palette on Breeze";
        Id = lookAndFeelId mode;
        License = "CC-BY-SA-4.0";
        Name = "Rot ${modeLabel mode}";
        Website = "";
      };
    };

  lookAndFeelDefaults =
    mode:
    let
      n = full.names mode;
    in
    ''
      [kdeglobals][KDE]
      widgetStyle=Breeze

      [kdeglobals][General]
      ColorScheme=${full.checkName "colour scheme" n.kdeColors}

      [kdeglobals][Icons]
      Theme=${full.checkName "icon theme" n.iconTheme}

      [plasmarc][Theme]
      name=default

      [Wallpaper]
      Image=${wallpaperId}

      [kcminputrc][Mouse]
      cursorTheme=breeze_cursors

      [kwinrc][org.kde.kdecoration2]
      library=org.kde.breeze
      theme=Breeze

      [ksplashrc][KSplash]
      Theme=org.kde.breeze.desktop
    '';

  wallpaperMetadata = builtins.toJSON {
    KPackageStructure = "Wallpaper/Images";
    KPlugin = {
      Authors = [ { Name = "Rot"; } ];
      Id = wallpaperId;
      License = "CC-BY-SA-4.0";
      Name = "Rot plain background";
    };
  };

  plainSvg = color: ''
    <svg xmlns="http://www.w3.org/2000/svg" width="1920" height="1080" viewBox="0 0 1920 1080">
      <rect width="1920" height="1080" fill="${color}"/>
    </svg>
  '';

  # Look-and-Feel packages and the plain wallpaper of the selected palette.
  rotPlasmaTheme = pkgs.runCommandLocal "rot-plasma" { nativeBuildInputs = [ pkgs.resvg ]; } ''
    ${lib.concatMapStrings (mode: ''
      lnf="$out/share/plasma/look-and-feel/${lookAndFeelId mode}"
      mkdir -p "$lnf/contents"
      install -m 0644 ${pkgs.writeText "metadata.json" (lookAndFeelMetadata mode)} "$lnf/metadata.json"
      install -m 0644 ${pkgs.writeText "defaults" (lookAndFeelDefaults mode)} "$lnf/contents/defaults"
    '') modes}

    wallpaper="$out/share/wallpapers/${wallpaperId}"
    mkdir -p "$wallpaper/contents/images" "$wallpaper/contents/images_dark"
    install -m 0644 ${pkgs.writeText "metadata.json" wallpaperMetadata} "$wallpaper/metadata.json"
    resvg ${pkgs.writeText "light.svg" (plainSvg (full.palette (modeOf "light")).background)} \
      "$wallpaper/contents/images/1920x1080.png"
    resvg ${pkgs.writeText "dark.svg" (plainSvg (full.palette (modeOf "dark")).background)} \
      "$wallpaper/contents/images_dark/1920x1080.png"
  '';

  tree = full.mkTree {
    name = "plasma-${theme}";
    settings = _: [ ];
  };

  # Breeze SDDM theme settings. The greeter draws light text on the
  # background in both modes (full.greeterBackground).
  sddmBreezeUser = pkgs.writeTextDir "share/sddm/themes/breeze/theme.conf.user" ''
    [General]
    type=color
    color=${full.greeterBackground}
    showlogo=shown
    logo=${cfg.packages.rot-branding}/share/rot/branding/rot-lockup-dark.svg
  '';
in
{
  config = lib.mkIf (cfg.desktop == "plasma") (
    lib.mkMerge [
      {
        services.desktopManager.plasma6.enable = true;

        # The Plasma module configures SDDM (package, Breeze theme, Wayland
        # greeter on KWin) but does not enable it.
        services.displayManager.sddm.enable = true;
        services.displayManager.defaultSession = "plasma";

        # KWallet is unlocked at login through PAM: the Plasma module enables
        # kwallet on the `login` service, and the sddm service includes
        # `login` (substack), so no separate sddm entry is needed.

        # Software comes from Nix; Discover would be installed whenever fwupd
        # or Flatpak is enabled.
        environment.plasma6.excludePackages = [ kde.discover ];

        assertions = full.protectedAssertions {
          option = "environment.plasma6.excludePackages";
          inherit excluded;
          packages = [ kde.konsole ];
        };

        environment.etc."xdg/kdeglobals".text = ''
          [KDE]
          LookAndFeelPackage=${lookAndFeelId systemMode}
          DefaultLightLookAndFeel=${lookAndFeelId "light"}
          DefaultDarkLookAndFeel=${lookAndFeelId "dark"}

          [General]
          font=${uiFont}
          fixed=${qtFont fonts.monoFont fonts.fontSize}
          menuFont=${uiFont}
          toolBarFont=${uiFont}
          smallestReadableFont=${qtFont fonts.font (lib.max 6 (fonts.fontSize - 2))}
          XftAntialias=true
          XftHintStyle=${rendering.xftHintStyle}
          XftSubPixel=none

          [WM]
          activeFont=${uiFont}
        '';

        environment.etc."rot/theme".source = tree;

        rot.session.themeApply = full.mkApply {
          name = "plasma";
          label = "Plasma";
          desktopNames = [ "KDE" ];
          inherit tree;
          runtimeInputs = [ kde.plasma-workspace ];
          hook = ''
            case "$mode" in
              dark) lnf=${lib.escapeShellArg (lookAndFeelId "dark")} ;;
              light) lnf=${lib.escapeShellArg (lookAndFeelId "light")} ;;
            esac
            if ! out=$(plasma-apply-lookandfeel --apply "$lnf" 2>&1); then
              die "plasma-apply-lookandfeel could not apply $lnf: $out"
            fi
          '';
        };
      }

      (lib.mkIf (!isNative) {
        # Profiles are found by file name (DefaultProfile) and by name.
        environment.etc."xdg/konsolerc".text = ''
          [Desktop Entry]
          DefaultProfile=Rot-${modeLabel systemMode}.profile

          [LightDarkTheme]
          SyncProfileWithSystemTheme=true
          LightThemeProfile=Rot Light
          DarkThemeProfile=Rot Dark
        '';

        environment.systemPackages = [
          rotPlasmaTheme
          (cfg.packages.rot-qt-colors.override { appearance = cfg.appearance; })
          cfg.packages.rot-icons
          sddmBreezeUser
        ];
      })
    ]
  );
}
