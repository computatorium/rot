# Application group `appimage`: appimage-run with binfmt registration, so
# AppImages start directly. They update themselves, outside Nix generations.
{
  config,
  lib,
  ...
}:
{
  config = lib.mkIf config.rot.groups.appimage.enable {
    programs.appimage = {
      enable = lib.mkDefault true;
      binfmt = lib.mkDefault true;
    };
  };
}
