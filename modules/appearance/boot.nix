# Boot branding: the Plymouth splash (rot.boot.splash; the Rot theme in the
# palette's colours for rot.appearance.mode, no delay, passphrase prompts
# included), quiet boot, and "Rot" as the name in boot menus, the getty
# greeting and os-release (ID stays "nixos"). Early graphics use the
# firmware's framebuffer; no KMS driver is forced into the initrd.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;
  splash = cfg.boot.splash && !cfg.installer.enable;

  # The splash draws in the palette's colours; `native` keeps Rot Minimal.
  themeLib = import ../../themes/lib.nix { inherit lib pkgs; };
  look = themeLib.look cfg.appearance;
  variant = m: if builtins.elem m look.modes then m else builtins.head look.modes;
  plymouth =
    if look.native then
      cfg.packages.rot-plymouth
    else
      cfg.packages.rot-plymouth.override {
        palette.rot-minimal = lib.genAttrs themeLib.modes (m: themeLib.roles look (variant m));
      };
in
{
  config = lib.mkMerge [
    {
      system.nixos.distroName = lib.mkDefault "Rot";
      system.nixos.extraOSReleaseArgs.LOGO = lib.mkDefault "rot";
    }

    (lib.mkIf splash {
      boot.plymouth = {
        enable = lib.mkDefault true;
        themePackages = [ plymouth ];
        theme = lib.mkDefault (if cfg.appearance.mode == "dark" then "rot" else "rot-light");
        # /etc/plymouth/logo.png, used by plymouth's built-in themes if one
        # is selected instead: the Rot application icon (48 px, as upstream).
        logo = lib.mkDefault "${cfg.packages.rot-branding}/share/rot/branding/png/rot-icon-48.png";
      };

      boot.kernelParams = lib.mkIf config.boot.plymouth.enable [
        "quiet"
        "rd.udev.log_level=3"
        "udev.log_priority=3"
      ];
    })
  ];
}
