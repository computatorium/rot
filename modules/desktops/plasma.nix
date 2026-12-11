# KDE Plasma 6 on Wayland with SDDM, KWallet, Plasma's portals and the native
# KDE applications; no Discover.
#
# The rot theme is a pair of Look-and-Feel packages (dark and light) over
# Breeze: Rot colour schemes, icons and a plain wallpaper, everything else
# Plasma's own. /etc/xdg/kdeglobals selects the package for the system mode
# and sets the fonts; Konsole gets Rot Dark/Light profiles. `native` selects
# Breeze / Breeze Dark. theme-apply runs plasma-apply-lookandfeel.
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
  qtFont = family: size: "${full.checkName "font" family},${toString size},-1,5,50,0,0,0,0,0";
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
        services.displayManager.sddm.enable = lib.mkDefault true;
        services.displayManager.defaultSession = lib.mkDefault "plasma";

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
