# Application group `print-scan`: printing and scanning integration.
#
# Works on every profile, including console-only installations; graphical
# front-ends are added only where a graphical session exists.
#
# Printing:
#   - CUPS, socket-activated (upstream `startWhenNeeded` default): cupsd
#     starts on the first client connection, not at boot. Members of
#     `wheel` administer printers (CUPS SystemGroup root wheel lpadmin).
#   - Drivers: CUPS, cups-filters and Ghostscript are always included by the
#     upstream module and cover IPP Everywhere/AirPrint/driverless printers,
#     the majority of current network and USB printers. Gutenprint adds
#     drivers for a wide range of older inkjet and laser models. HPLIP is
#     not included by default: it is large (Python/Qt toolbox) and only
#     needed for HP devices that lack driverless support; add
#     `services.printing.drivers = [ pkgs.hplip ];` for such a device.
#   - Discovery: Avahi with the IPv4 mDNS NSS module, so `.local` names and
#     DNS-SD (IPP Everywhere) printers resolve. cups-browsed is disabled: CUPS
#     itself lists and creates temporary queues for DNS-SD printers on
#     demand for print dialogs, so the always-running browsed daemon adds
#     nothing for local discovery.
#
# Scanning:
#   - SANE with sane-airscan (eSCL/AirScan and WSD, driverless network and
#     IPP-over-USB scanners). SANE's own `escl` backend finds the same
#     devices; it is disabled so each scanner appears once.
#   - Locally logged-in users reach scanners through udev `uaccess` tags
#     without group membership. The `scanner` group (and `lp` for
#     printer/scanner combinations) is only needed for access outside a
#     local seat; the installer adds the administrator to `lp` and
#     `scanner` so that remote sessions work too. Additional users need
#     `extraGroups = [ "lp" "scanner" ]` in configuration.nix for that case.
#   - USB devices that only offer IPP-over-USB need
#     `services.ipp-usb.enable = true;` (not enabled by default because the
#     upstream module turns on Avahi address publishing on every interface).
#
# Graphical front-ends:
#   lean, xfce, lxqt      system-config-printer and Document Scanner
#   mate, cinnamon        native modules add system-config-printer when CUPS
#                         is enabled; Document Scanner added
#   plasma                print-manager and Skanpage, added upstream when
#                         CUPS/SANE are enabled
#   gnome                 Settings' printer panel and Document Scanner are
#                         native; Document Scanner is removed when the group
#                         is disabled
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
        enable = true;
        drivers = [ pkgs.gutenprint ];
        browsed.enable = lib.mkDefault false;
      };

      services.avahi = {
        enable = true;
        nssmdns4 = true;
      };

      hardware.sane = {
        enable = true;
        extraBackends = [ pkgs.sane-airscan ];
        disabledDefaultBackends = [ "escl" ];
      };
    })

    (lib.mkIf (enabled && (g.lean || on "xfce" || on "lxqt")) {
      programs.system-config-printer.enable = true;
    })

    (lib.mkIf (enabled && g.graphical && !(on "gnome" || on "plasma")) {
      environment.systemPackages = [ pkgs.simple-scan ];
    })

    (g.removeNative "print-scan" { gnome = [ pkgs.simple-scan ]; })
  ];
}
