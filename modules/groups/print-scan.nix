# Application group `print-scan`: CUPS (socket-activated; driverless printers
# plus Gutenprint), Avahi mDNS discovery and SANE with sane-airscan, on every
# profile, with graphical front-ends where the desktop lacks native ones.
#
# For HP devices without driverless support add
# `services.printing.drivers = [ pkgs.hplip ];`; for IPP-over-USB-only
# devices, `services.ipp-usb.enable = true;`. Users other than the
# administrator need `extraGroups = [ "lp" "scanner" ]` for remote sessions.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  g = import ./lib.nix { inherit config lib; };
  enabled = g.enabled "print-scan";
  inherit (g) on;
in
{
  config = lib.mkMerge [
    (lib.mkIf enabled {
      services.printing = {
        enable = lib.mkDefault true;
        drivers = [ pkgs.gutenprint ];
        browsed.enable = lib.mkDefault false;
      };

      services.avahi = {
        enable = lib.mkDefault true;
        nssmdns4 = lib.mkDefault true;
      };

      hardware.sane = {
        enable = lib.mkDefault true;
        extraBackends = [ pkgs.sane-airscan ];
        disabledDefaultBackends = [ "escl" ];
      };
    })

    (lib.mkIf (enabled && (g.lean || on "xfce" || on "lxqt")) {
      programs.system-config-printer.enable = lib.mkDefault true;
    })

    (lib.mkIf (enabled && g.graphical && !(on "gnome" || on "plasma")) {
      environment.systemPackages = [ pkgs.simple-scan ];
    })

    (g.removeNative "print-scan" { gnome = [ pkgs.simple-scan ]; })
  ];
}
