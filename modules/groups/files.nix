# Application group `files`: file manager, archives, trash and removable
# media.
#
# Lean profiles (Rot's choice):
#   - Thunar (programs.thunar) with thunar-archive-plugin and thunar-volman.
#   - Engrampa as the archive manager. thunar-archive-plugin looks for
#     `<default archive handler>.tap` only in its own libexec directory
#     (LIBEXECDIR is fixed at build time), and it ships engrampa.tap,
#     file-roller.tap, ark.tap and peazip.tap. xarchiver's own .tap would
#     therefore never be found without rebuilding the plugin. Engrampa is
#     the lighter of the integrating managers (GTK3, links caja/mate-desktop
#     libraries; File Roller is GTK4/libadwaita and links Nautilus).
#     Engrampa drives command-line tools; tar, gzip, bzip2, xz and zstd are
#     part of the base system, zip/unzip and 7-Zip (`7zz`, free build
#     without RAR code) are added here.
#   - GVfs: trash (trash://), MTP phones, cameras (gphoto2), removable media
#     through UDisks2, and network locations (SFTP/SMB/DAV). It is the GIO
#     backend Thunar uses for all of these, so it is required for the
#     group's capability. The plain `pkgs.gvfs` build is used instead of the
#     GNOME build: it drops GNOME Online Accounts, OneDrive and keyring
#     integration (network-share passwords are then not stored in the
#     keyring), which keeps GOA and its dependencies off lean systems.
#     GVfs daemons are D-Bus/user-unit activated, not started at login.
#   - Tumbler: D-Bus-activated thumbnailer service used by Thunar.
#
# Full profiles keep their native file manager. The file managers are
# protected: Nautilus implements GNOME's file chooser portal backend,
# Xfce enables Thunar unconditionally (`programs.thunar.enable = true`)
# and xfdesktop uses it, PCManFM-Qt is in LXQt's core set and draws the
# desktop, Caja draws MATE's desktop, Nemo is in Cinnamon's core set and
# draws its desktop. Dolphin is optional in Plasma (KIO provides the file
# dialogs) and is removed together with Ark when the group is disabled.
# Only the archive managers and file-manager add-ons are removable elsewhere.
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
        enable = true;
        plugins = thunarPlugins;
      };
      environment.systemPackages = archiveTools;

      # The GVfs module also enables UDisks2.
      services.gvfs = {
        enable = true;
        package = lib.mkDefault pkgs.gvfs;
      };
      services.tumbler.enable = true;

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
