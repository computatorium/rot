# Application group `desktop-tools`: GNOME Disks and System Monitor on lean
# profiles (the session already has network, audio, Bluetooth and display
# controls). Full profiles keep their native tools and gain only what is
# missing (Partition Manager on Plasma, Disks or System Monitor elsewhere).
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
      programs.gnome-disks.enable = lib.mkDefault true;
      services.udisks2.enable = lib.mkDefault true;
    })
    (lib.mkIf (enabled && (g.lean || on "cinnamon")) {
      environment.systemPackages = [ pkgs.gnome-system-monitor ];
    })
    (lib.mkIf (enabled && on "plasma") {
      programs.partition-manager.enable = lib.mkDefault true;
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
