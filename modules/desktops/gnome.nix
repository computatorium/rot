# GNOME: the upstream GNOME module with GDM (Wayland), GNOME's own portals,
# keyring and core applications.
#
# Appearance adapter. GNOME's settings system is GSettings/dconf, so Rot
# Minimal/Contrast is a set of dconf defaults in the system `user` profile
# (above the shared appearance database) plus the same keys applied live by
# /etc/rot/theme-apply:
#
#   org.gnome.desktop.interface   gtk-theme (GTK 3 applications), icon-theme,
#                                 color-scheme, accent-color from the accent;
#                                 fonts (rot.appearance.fonts, either theme)
#                                 as system defaults only, so a font chosen
#                                 in Settings survives mode switches
#   org.gnome.desktop.background  plain colour from the palette
#   org.gnome.desktop.screensaver plain colour from the palette
#
# GNOME Shell keeps its own look: Rot loads no Shell user theme or CSS, so the
# top bar, overview and dialogs follow only GNOME's own light/dark style and
# the slate accent. libadwaita applications ignore GTK themes and follow
# color-scheme and accent-color, which Rot sets. `native` restores GNOME's
# own interface values (Adwaita, blue accent, upstream wallpaper) and still
# switches dark/light.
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

  excluded = config.environment.gnome.excludePackages;
  isExcluded = pkg: lib.any (x: lib.getName x == lib.getName pkg) excluded;

  interfacePath = "/org/gnome/desktop/interface/";
  interface =
    key: value:
    full.gsetting {
      schema = "org.gnome.desktop.interface";
      path = interfacePath;
      inherit key value;
    };

  # rot.appearance.fonts with either theme (its GNOME defaults are GNOME's
  # own Adwaita Sans/Mono 11); documents one point larger, as GNOME does.
  fonts =
    let
      f = full.look.fonts;
      ui = full.checkName "font" f.font;
    in
    {
      font-name = "${ui} ${toString f.fontSize}";
      document-font-name = "${ui} ${toString (f.fontSize + 1)}";
      monospace-font-name = "${full.checkName "monospace font" f.monoFont} ${toString f.fontSize}";
    };

  plainBackground =
    schemaName: mode:
    let
      schema = "org.gnome.desktop.${schemaName}";
      path = "/org/gnome/desktop/${schemaName}/";
      p = if isNative then null else full.palette mode;
      set =
        key: value:
        full.gsetting {
          inherit
            schema
            path
            key
            value
            ;
        };
    in
    [
      (set "picture-options" (if isNative then null else "none"))
      (set "primary-color" (if isNative then null else p.background))
      (set "color-shading-type" (if isNative then null else "solid"))
    ];

  # Settings this profile applies per mode. gtk-theme, icon-theme,
  # cursor and color-scheme are applied live by rot-gsettings-apply.
  settings = mode: plainBackground "background" mode ++ plainBackground "screensaver" mode;

  # System-mode interface defaults, above the shared appearance database so
  # that GNOME's own values win for `native`.
  interfaceDefaults =
    let
      n = full.names systemMode;
    in
    [
      (interface "gtk-theme" n.gtkTheme)
      (interface "icon-theme" n.iconTheme)
      (interface "color-scheme" n.colorScheme)
      (interface "accent-color" (if isNative then "blue" else full.look.gnomeAccent systemMode))
    ]
    ++ lib.mapAttrsToList interface fonts;

  tree = full.mkTree {
    name = "gnome-${theme}";
    inherit settings;
    schemaPackages = [ pkgs.gsettings-desktop-schemas ];
  };

  # Dash favourites: GNOME's defaults without the excluded applications, with
  # the web group's default browser (its x-scheme-handler/http application)
  # in the first slot.
  session = import ./common/session-lib.nix { inherit config lib pkgs; };
  browser = session.groupApps.browser;
  favoriteApps = lib.unique (
    lib.optional (browser != null) "${browser}.desktop"
    ++ map (a: a.id) (
      lib.filter (a: !(isExcluded a.pkg)) [
        {
          id = "org.gnome.Epiphany.desktop";
          pkg = pkgs.epiphany;
        }
        {
          id = "org.gnome.Calendar.desktop";
          pkg = pkgs.gnome-calendar;
        }
        {
          id = "org.gnome.Music.desktop";
          pkg = pkgs.gnome-music;
        }
        {
          id = "org.gnome.TextEditor.desktop";
          pkg = pkgs.gnome-text-editor;
        }
        {
          id = "org.gnome.Nautilus.desktop";
          pkg = pkgs.nautilus;
        }
      ]
    )
  );
in
{
  config = lib.mkIf (cfg.desktop == "gnome") (
    lib.mkMerge [
      {
        services.desktopManager.gnome.enable = true;
        services.displayManager.gdm.enable = true;
        services.displayManager.defaultSession = "gnome";

        # GNOME Shell's gschema override for the dash, kept in GNOME's format.
        services.desktopManager.gnome.favoriteAppsOverride = ''
          [org.gnome.shell]
          favorite-apps=[ ${lib.concatMapStringsSep ", " (id: "'${id}'") favoriteApps} ]
        '';

        assertions = full.protectedAssertions {
          option = "environment.gnome.excludePackages";
          inherit excluded;
          packages = [
            pkgs.gnome-shell
            pkgs.gnome-control-center
            pkgs.gnome-console
          ];
        };

        programs.dconf.profiles.user.databases = lib.mkBefore [
          (full.dconfDatabase (settings systemMode ++ interfaceDefaults))
        ];

        environment.etc."rot/theme".source = tree;

        rot.session.themeApply = full.mkApply {
          name = "gnome";
          label = "GNOME";
          desktopNames = [ "GNOME" ];
          inherit tree;
          gnomeInterface = true;
        };
      }

      (lib.mkIf (!isNative) {
        # The Rot mark under the user list. GDM's greeter is dark in both
        # modes, so the white-ink artwork is used.
        programs.dconf.profiles.gdm.databases = lib.mkBefore [
          {
            settings."org/gnome/login-screen".logo =
              "${cfg.packages.rot-branding}/share/rot/branding/rot-lockup-dark.svg";
          }
        ];
      })
    ]
  );
}
