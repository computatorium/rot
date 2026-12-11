# Base of every graphical profile (lean and full): audio, graphics, the
# desktop plumbing applications expect, and the per-user appearance link.
#
# Values a full desktop module sets itself are mkDefault here, so Plasma,
# GNOME and the rest keep their own choices.
#
# Also shared by every graphical profile: the assertion that exactly one
# login manager runs (the catalog's `login`), and the LightDM GTK greeter's
# Rot appearance (i3, awesome, bspwm, Openbox, Xfce, MATE) in the system
# mode. Bluetooth stays with upstream
# (hardware.bluetooth, set by the hardware modules); XWayland is enabled per
# profile; portal backends and routing are added by each profile.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;
  catalog = import ../../../catalog.nix;
  d = catalog.desktops.${cfg.desktop};
  enabled = d.preset != "console" && !cfg.installer.enable;

  themeLib = import ../../../themes/lib.nix { inherit lib pkgs; };
  inherit (cfg.appearance) theme mode;
  look = themeLib.look cfg.appearance;

  # Every login manager module of the pinned Nixpkgs that can start a
  # graphical session.
  dm = config.services.displayManager;
  xdm = config.services.xserver.displayManager;
  loginManagers = builtins.attrNames (
    lib.filterAttrs (_: on: on) {
      gdm = dm.gdm.enable;
      sddm = dm.sddm.enable;
      lightdm = xdm.lightdm.enable;
      greetd = config.services.greetd.enable;
      ly = dm.ly.enable;
      lemurs = dm.lemurs.enable;
      plasma-login-manager = dm.plasma-login-manager.enable;
      cosmic-greeter = dm.cosmic-greeter.enable;
      startx = xdm.startx.enable;
      sx = xdm.sx.enable;
      xpra = xdm.xpra.enable;
    }
  );
in
{
  config = lib.mkIf enabled (
    lib.mkMerge [
      {
        assertions = [
          {
            assertion = loginManagers == [ d.login ];
            message = ''
              rot.desktop = "${cfg.desktop}" uses exactly one login manager, ${d.login}.
              Enabled login managers: ${
                if loginManagers == [ ] then "none" else lib.concatStringsSep ", " loginManagers
              }.
            '';
          }
        ];

        # Audio: PipeWire with WirePlumber, ALSA and PulseAudio clients.
        services.pipewire = {
          enable = lib.mkDefault true;
          wireplumber.enable = lib.mkDefault true;
          alsa.enable = lib.mkDefault true;
          # 32-bit ALSA clients exist only on x86_64 (i686 compatibility).
          alsa.support32Bit = lib.mkDefault pkgs.stdenv.hostPlatform.isx86_64;
          pulse.enable = lib.mkDefault true;
        };
        services.pulseaudio.enable = lib.mkDefault false;
        security.rtkit.enable = lib.mkDefault true;

        # Graphics, privileges and settings storage.
        hardware.graphics.enable = lib.mkDefault true;
        security.polkit.enable = lib.mkDefault true;
        programs.dconf.enable = lib.mkDefault true;

        # Portals: profiles add their backends and per-desktop routing.
        xdg.portal.enable = lib.mkDefault true;

        # Removable media and power state for file managers and bars.
        services.udisks2.enable = lib.mkDefault true;
        services.upower.enable = lib.mkDefault true;

        environment.systemPackages = [
          pkgs.xdg-utils
          pkgs.shared-mime-info
          pkgs.desktop-file-utils
        ];

        # The per-user appearance link ~/.local/state/rot/theme is created
        # by modules/appearance/default.nix (user tmpfiles).
      }

      # LightDM GTK greeter: the Rot GTK theme, icons, cursor and font of the
      # system mode (the greeter runs before any user's `rot theme`). Only
      # defaults, so a configuration can still choose its own. The upstream
      # module sets the background with mkDefault; 900 takes precedence over
      # that and yields to a plain definition. Cinnamon's Slick greeter is
      # configured by cinnamon.nix.
      (lib.mkIf (xdm.lightdm.enable && theme != "native") (
        let
          n = themeLib.names look mode;
          p = themeLib.roles look mode;
        in
        {
          services.xserver.displayManager.lightdm = {
            background = lib.mkOverride 900 p.background;
            greeters.gtk = {
              theme = {
                name = lib.mkDefault n.gtkTheme;
                package = lib.mkDefault (cfg.packages.rot-gtk-theme.override { appearance = cfg.appearance; });
              };
              iconTheme = {
                name = lib.mkDefault n.iconTheme;
                package = lib.mkDefault cfg.packages.rot-icons;
              };
              cursorTheme = {
                name = lib.mkDefault n.cursorTheme;
                size = lib.mkDefault n.cursorSize;
              };
              clock-format = lib.mkDefault "%a %d %b  %H:%M";
              extraConfig = ''
                font-name = ${p.font} ${toString p.fontSize}
              '';
            };
          };
        }
      ))

      (lib.mkIf (d.display == "wayland") {
        # Chromium/Electron applications use Wayland natively.
        environment.sessionVariables.NIXOS_OZONE_WL = "1";
      })
    ]
  );
}
