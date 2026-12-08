# Rot options written in Nix.
#
# The everyday choices live in ./rot.json and are changed with commands:
#
#   rot set desktop plasma          rot list desktops|themes|machines
#   rot set theme rot-contrast      rot set mode light
#   rot set splash off              rot set machine apple-j293
#   rot set nvidia open             rot set laptop on
#   rot group enable office         rot group list
#   rot pkg add arch:spotify        rot get
#
# or by editing it with `rot edit rot`. rot.json holds only explicit
# choices; anything left out follows the Rot release's defaults for the
# chosen desktop. A value set both there and here is a conflict, so keep
# each setting in one place.
#
# Use this file for Rot options that rot.json does not hold. `rot option
# rot.<name>` describes any of them; other software belongs in
# configuration.nix.
{ ... }:
{
  # Scale of the built-in display (graphical desktops):
  # rot.hardware.internalDisplay = {
  #   name = "eDP-1";
  #   scale = 1.5;
  # };

  # Users who get the foreign-packages containers (default: every normal user):
  # rot.foreign.users = [ "rot" ];

  # hardware.bluetooth.enable = true;
}
