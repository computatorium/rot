# Application group `files`. Lean profiles get Thunar with its archive and
# volume plugins, Engrampa (the lightest manager thunar-archive-plugin can
# call), zip/unzip and 7-Zip, GVfs (trash, phones, cameras, removable media
# and network locations; the plain build, without GNOME Online Accounts) and
# Tumbler. Full profiles keep their native file manager, which their desktop
# needs; only archive managers and add-ons are removable there.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  g = import ./lib.nix { inherit config lib; };
  enabled = g.enabled "files";

  archiveDesktop = "engrampa.desktop";
  archiveTypes = [
    "application/zip"
    "application/x-zip-compressed"
    "application/x-7z-compressed"
    "application/x-tar"
    "application/x-compressed-tar"
    "application/x-bzip-compressed-tar"
    "application/x-bzip2-compressed-tar"
    "application/x-xz-compressed-tar"
    "application/x-zstd-compressed-tar"
    "application/gzip"
    "application/x-bzip"
    "application/x-bzip2"
    "application/x-xz"
    "application/zstd"
    "application/x-cpio"
    "application/java-archive"
  ];

  # Archive manager and the tools it drives, shared by lean profiles and
  # Xfce (which ships Thunar but no archive manager).
  archiveTools = with pkgs; [
    engrampa
    zip
    unzip
    _7zz
  ];
  thunarPlugins = with pkgs; [
    thunar-archive-plugin
    thunar-volman
  ];
in
{
  config = lib.mkMerge [
    (lib.mkIf (enabled && g.lean) {
      programs.thunar = {
        enable = lib.mkDefault true;
        plugins = thunarPlugins;
      };
      environment.systemPackages = archiveTools;

      # The GVfs module also enables UDisks2.
      services.gvfs = {
        enable = lib.mkDefault true;
        package = lib.mkDefault pkgs.gvfs;
      };
      services.tumbler.enable = lib.mkDefault true;

      xdg.mime.defaultApplications = {
        "inode/directory" = "thunar.desktop";
      }
      // lib.genAttrs archiveTypes (_: archiveDesktop);
    })

    # Xfce: Thunar, GVfs and Tumbler are native; add the archive and volume
    # plugins and an archive manager the plugin can drive.
    (lib.mkIf (enabled && g.on "xfce") {
      programs.thunar.plugins = thunarPlugins;
      environment.systemPackages = archiveTools;
      xdg.mime.defaultApplications = lib.genAttrs archiveTypes (_: archiveDesktop);
    })

    # Removals when the group is disabled on a full desktop. GNOME: Nautilus
    # handles archives itself (gnome-autoar) and is protected; Xfce: Thunar
    # is protected and ships no archive manager. Nothing to remove there.
    (g.removeNative "files" {
      plasma = with pkgs.kdePackages; [
        dolphin
        dolphin-plugins
        baloo-widgets
        ark
      ];
      lxqt = [ pkgs.lxqt.lxqt-archiver ];
      mate = [ pkgs.engrampa ];
      cinnamon = [ pkgs.file-roller ];
    })
  ];
}
