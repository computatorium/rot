# Cinnamon on X11 with LightDM and the Slick greeter, Cinnamon's portals and
# the native applications; GNOME Terminal is the terminal. The appearance is
# dconf defaults for the system mode, applied live by theme-apply; the panel
# keeps Mint-Y (Rot ships no Cinnamon shell theme). Fonts are defaults only,
# so a font chosen in Cinnamon's settings survives mode switches. `native`
# keeps the Linux Mint artwork.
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

  excluded = config.environment.cinnamon.excludePackages;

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
  interface = setting "org.cinnamon.desktop.interface" "/org/cinnamon/desktop/interface/";
  wm = setting "org.cinnamon.desktop.wm.preferences" "/org/cinnamon/desktop/wm/preferences/";
  shellTheme = setting "org.cinnamon.theme" "/org/cinnamon/theme/";
  background = setting "org.cinnamon.desktop.background" "/org/cinnamon/desktop/background/";
  portal = setting "org.x.apps.portal" "/org/x/apps/portal/";
  # GNOME Terminal's built-in default profile (org.gnome.Terminal.ProfilesList).
  terminal =
    key: value:
    full.gsetting {
      schema = "org.gnome.Terminal.Legacy.Profile";
      path = "/org/gnome/terminal/legacy/profiles:/:b1dcc9dd-5262-4d8d-a863-c897e6d979b9/";
      relocatable = true;
      inherit key value;
    };
  # Only the key names are read in native mode, which has no palette.
  terminalValues =
    mode:
    let
      t = full.tokens mode;
    in
    {
      use-theme-colors = false;
      foreground-color = t.text;
      background-color = t.background;
      bold-color-same-as-fg = true;
      palette = map (i: t."ansi${toString i}") (lib.range 0 15);
      cursor-colors-set = true;
      cursor-background-color = t.accent;
      cursor-foreground-color = t.accentText;
      highlight-colors-set = true;
      highlight-background-color = t.selection;
      highlight-foreground-color = t.selectionText;
    };

  fonts = full.look.fonts;
  xsettings = setting "org.cinnamon.settings-daemon.plugins.xsettings" "/org/cinnamon/settings-daemon/plugins/xsettings/";
  fontDefaults =
    let
      r = full.themeLib.fontRendering cfg.hardware.internalDisplay;
    in
    [
      (interface "font-name" "${full.checkName "font" fonts.font} ${toString fonts.fontSize}")
      (xsettings "antialiasing" r.antialias)
      (xsettings "hinting" r.hinting)
    ];

  # Linux Mint's dark variant of the module's default Mint-Y-Aqua.
  mintDark = "Mint-Y-Dark-Aqua";

  settings =
    mode:
    let
      dark = mode == "dark";
      n = full.names mode;
      p = full.palette mode;
      shellNative = shellTheme "name" (if dark then mintDark else null);
    in
    [
      (portal "color-scheme" n.colorScheme)
    ]
    ++ (
      if isNative then
        [
          (interface "gtk-theme" (if dark then mintDark else null))
          (interface "icon-theme" null)
          (wm "theme" (if dark then mintDark else null))
          shellNative
          (background "picture-options" null)
          (background "primary-color" null)
          (background "color-shading-type" null)
        ]
        ++ map (k: terminal k null) (builtins.attrNames (terminalValues mode))
      else
        [
          (interface "gtk-theme" (full.checkName "GTK theme" n.gtkTheme))
          (interface "icon-theme" (full.checkName "icon theme" n.iconTheme))
          (wm "theme" n.gtkTheme)
          shellNative
          (background "picture-options" "none")
          (background "primary-color" p.background)
          (background "color-shading-type" "solid")
        ]
        ++ lib.mapAttrsToList terminal (terminalValues mode)
    );

  tree = full.mkTree {
    name = "cinnamon-${theme}";
    inherit settings;
    schemaPackages = with pkgs; [
      cinnamon-desktop
      cinnamon
      cinnamon-settings-daemon
      xapp
      gnome-terminal
    ];
  };

  greeter = full.names systemMode;
in
{
  config = lib.mkIf (cfg.desktop == "cinnamon") (
    lib.mkMerge [
      {
        services.xserver.enable = true;
        services.xserver.desktopManager.cinnamon.enable = true;
        services.xserver.displayManager.lightdm.enable = lib.mkDefault true;
        services.displayManager.defaultSession = lib.mkDefault "cinnamon";

        assertions = [
          {
            assertion = config.services.xserver.displayManager.lightdm.greeters.slick.enable;
            message = ''
              rot.desktop = "cinnamon" uses LightDM with the Slick greeter, as the upstream
              Cinnamon module does; services.xserver.displayManager.lightdm.greeters.slick.enable
              must stay true.
            '';
          }
        ]
        ++ full.protectedAssertions {
          option = "environment.cinnamon.excludePackages";
          inherit excluded;
          packages = [ pkgs.gnome-terminal ];
        }
        # The native dark appearance and the shell theme of every theme
        # come from mint-themes.
        ++ full.protectedAssertions {
          option = "environment.cinnamon.excludePackages (needed for the Mint-Y shell and native themes)";
          inherit excluded;
          packages = [ pkgs.mint-themes ];
        };

        programs.dconf.profiles.user.databases = lib.mkBefore [
          (full.dconfDatabase (settings systemMode ++ fontDefaults))
        ];

        environment.etc."rot/theme".source = tree;

        rot.session.themeApply = full.mkApply {
          name = "cinnamon";
          label = "Cinnamon";
          desktopNames = [ "X-Cinnamon" ];
          inherit tree;
          gnomeInterface = true;
        };
      }

      (lib.mkIf (!isNative) {
        # Slick draws light text over the background in both modes, so the
        # greeter background and the white-ink lockup are used. Priority 900
        # beats the upstream mkDefault values and yields to a plain definition.
        services.xserver.displayManager.lightdm = {
          background = lib.mkOverride 900 full.greeterBackground;
          greeters.slick = {
            theme = {
              name = lib.mkOverride 900 greeter.gtkTheme;
              package = lib.mkOverride 900 (cfg.packages.rot-gtk-theme.override { appearance = cfg.appearance; });
            };
            iconTheme = {
              name = lib.mkOverride 900 greeter.iconTheme;
              package = lib.mkOverride 900 cfg.packages.rot-icons;
            };
            extraConfig = ''
              logo=${cfg.packages.rot-branding}/share/rot/branding/png/rot-lockup-dark-48.png
            '';
          };
        };
      })
    ]
  );
}
