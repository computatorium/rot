# Touchpad defaults: tap to click and no pointer jumps while typing.
#
# Sway and niri set both in their own configuration, Hyprland, GNOME,
# Cinnamon and Plasma do so by default. X11 sessions get them from the
# libinput driver (NixOS turns tapping on but disable-while-typing off);
# MATE's settings daemon applies its own defaults, both off upstream.
{
  config,
  lib,
  ...
}:
{
  config = lib.mkMerge [
    {
      services.libinput.touchpad.disableWhileTyping = lib.mkDefault true;
    }

    (lib.mkIf (config.rot.desktop == "mate") {
      programs.dconf.profiles.user.databases = [
        {
          settings."org/mate/desktop/peripherals/touchpad" = {
            tap-to-click = true;
            disable-while-typing = true;
          };
        }
      ];
    })
  ];
}
