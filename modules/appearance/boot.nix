# Boot branding: Plymouth splash, quiet boot, distribution name.
#
# Splash (rot.boot.splash, not in installer images):
#   - upstream `boot.plymouth` with the Rot script theme from
#     assets/splash: `rot` (dark) or `rot-light`, chosen by
#     rot.appearance.mode, drawn in the colours of rot.appearance.palette.
#     A user's `rot theme` never touches it, so the
#     initrd is rebuilt only when the system configuration changes.
#   - No delay: ShowDelay stays at its upstream default (0) and the theme has
#     no animation or minimum display time; plymouth quits as soon as the
#     display manager or getty takes over.
#   - Encryption prompts: stage 1 is always systemd at this Nixpkgs revision
#     (modules/base/boot.nix); plymouth-start pulls in plymouth's own
#     systemd-ask-password-plymouth.path, so systemd-cryptsetup's passphrase
#     requests (including retries after a wrong passphrase) are shown by the
#     theme. Without a usable display plymouthd runs its text (details)
#     plugin on the console, and if plymouthd is not running at all the
#     regular console password agent answers; root unlock never depends on
#     graphics. Esc toggles the boot messages at any time.
#   - Early graphics: PCs use whatever framebuffer the firmware handed over
#     (simpledrm, built into the Nixpkgs kernel) until the GPU's own driver
#     loads; no KMS driver is forced into the initrd, which keeps the initrd
#     small and avoids per-GPU breakage. Apple Silicon likewise uses the
#     simple framebuffer that m1n1/U-Boot describe in the device tree;
#     appledrm is not added to the initrd (nixos-apple-silicon does not list
#     it there, and the display controller firmware handover is only
#     needed by the full driver in stage 2).
#   - Greeter handoff is upstream's: display-manager.service (GDM, SDDM,
#     LightDM) quits plymouth itself, greetd orders after
#     plymouth-quit-wait.service unless `greeterManagesPlymouth` is set, and
#     getty@tty1 also orders after plymouth-quit-wait.service.
#   - Quiet kernel and udev logging (errors still reach the console and the
#     journal); the plymouth module itself adds `splash`.
#
# All systems: the distribution name shown in boot menus, getty greeting and
# os-release NAME/PRETTY_NAME is "Rot"; os-release ID stays "nixos" (the
# system is NixOS, and tools key on that ID). LOGO names the `rot` icon.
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
