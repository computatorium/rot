# Application group `appimage`: run AppImage files directly.
#
#   - programs.appimage installs appimage-run, an FHS environment with the
#     libraries AppImages commonly expect (FUSE is enabled by the module).
#   - binfmt registration for AppImage type 1 and type 2 magic bytes, so an
#     executable AppImage starts with `./App.AppImage` or from a file
#     manager without calling appimage-run explicitly.
#   - appimage-run.desktop declares the AppImage MIME types and is the
#     handler offered by file managers.
#
# AppImages keep their own update mechanism and are not part of Nix
# generations. ARM64: only aarch64 AppImages run; the binfmt rule matches
# AppImage magic regardless of architecture, so an x86-64 AppImage fails
# with an exec format error instead of being emulated.
{
  config,
  lib,
  ...
}:
{
  config = lib.mkIf config.rot.groups.appimage.enable {
    programs.appimage = {
      enable = true;
      binfmt = true;
    };
  };
}
