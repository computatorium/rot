# Known machine profiles from catalog.nix (`machines`).
#
# A profile only supplies defaults for things the hardware itself
# determines: whether it is a laptop, its built-in panel and the panel's
# default scale, and devices such as the Touch Bar. Every value is a
# mkDefault, so rot.nix or configuration.nix can override it. Platform
# support (kernel, firmware, audio, boot) belongs to modules/platforms/.
#
# Scaling: `rot.hardware.internalDisplay` names the built-in connector and
# its scale; window-manager profiles apply it to that output only (for
# example a Sway `output eDP-1 scale 2` rule). External displays keep the
# compositor's own choice and full desktops keep their per-user display
# settings, so no global scale is ever forced.
{
  config,
  lib,
  ...
}:
let
  catalog = import ../../catalog.nix;
  machineId = config.rot.hardware.machine;
  machine = if machineId == null then null else catalog.machines.${machineId};
in
{
  config = lib.mkIf (machine != null) (
    lib.mkMerge [
      {
        rot.hardware.laptop = lib.mkDefault machine.laptop;
        rot.hardware.internalDisplay = lib.mkDefault machine.internalDisplay;
      }

      # tiny-dfr (hardware.apple.touchBar, nixos/modules/hardware/apple-touchbar.nix)
      # draws the function and media keys on the Touch Bar.
      (lib.mkIf machine.touchBar {
        hardware.apple.touchBar.enable = lib.mkDefault true;
      })
    ]
  );
}
