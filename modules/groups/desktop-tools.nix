# Application group `desktop-tools`: additional graphical settings, disk and
# device utilities.
#
# Lean profiles already provide network (nm-applet), audio (pavucontrol),
# Bluetooth (blueman, when Bluetooth is enabled) and display (wdisplays or
# arandr) controls through the session itself; those are protected session
# components and are not repeated here. This group adds:
#   - GNOME Disks (programs.gnome-disks): partitioning, formatting USB
#     media, disk images and SMART data through UDisks2, the same service
#     that mounts removable media; nothing else in the lean session covers
#     this.
#   - GNOME System Monitor: processes, resource graphs and file-system usage
#     in one window, launched on demand (no background service).
#
# Full profiles keep their native tools and gain only what is missing:
#   plasma    System Settings, Info Center, System Monitor (required)
#             -> KDE Partition Manager added (programs.partition-manager)
#   gnome     Settings (protected), Disks, System Monitor, Disk Usage
#             Analyzer, Logs                       (removable)
#   xfce      Settings Manager, power manager (protected), Task Manager
#             (removable)                          -> GNOME Disks added
#   lxqt      Configuration Center, LXQt Admin (core), Qps (removable)
#                                                  -> GNOME Disks added
#   mate      Control Center, power manager (protected), System Monitor
#             (removable)                          -> GNOME Disks added
#   cinnamon  System Settings (protected), Disks (removable)
#                                                  -> GNOME System Monitor added
{
  config,
  lib,
  pkgs,
  ...
}:
let
  g = import ./lib.nix { inherit config lib; };
  enabled = g.enabled "desktop-tools";
  inherit (g) on;
in
{
  config = lib.mkMerge [
    # programs.gnome-disks installs the application only; the UDisks2 daemon
    # it talks to is a separate service.
    (lib.mkIf (enabled && (g.lean || on "xfce" || on "lxqt" || on "mate")) {
      programs.gnome-disks.enable = true;
      services.udisks2.enable = true;
    })
    (lib.mkIf (enabled && (g.lean || on "cinnamon")) {
      environment.systemPackages = [ pkgs.gnome-system-monitor ];
    })
    (lib.mkIf (enabled && on "plasma") {
      programs.partition-manager.enable = true;
    })

    # Removals when the group is disabled on a full desktop. Settings
    # applications and power managers are protected and never listed.
    # gnome-disk-utility is installed on GNOME through programs.gnome-disks,
    # whose upstream default checks GNOME's exclusion list.
    (g.removeNative "desktop-tools" {
      gnome = with pkgs; [
        gnome-disk-utility
        gnome-system-monitor
        baobab
        gnome-logs
      ];
      xfce = [ pkgs.xfce4-taskmanager ];
      lxqt = [ pkgs.lxqt.qps ];
      mate = [ pkgs.mate-system-monitor ];
      cinnamon = [ pkgs.gnome-disk-utility ];
    })
  ];
}
