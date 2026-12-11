# Boot loader policy: systemd-boot on both platforms (on Apple Silicon behind
# m1n1 and U-Boot). systemd is the only stage 1 at this Nixpkgs revision.
# Boot counting rolls a generation that never reaches boot-complete.target
# back to the newest good one. Installer images use their own loader.
{
  config,
  lib,
  ...
}:
let
  cfg = config.rot;
in
{
  config = lib.mkIf (!cfg.installer.enable) {
    boot.loader = {
      systemd-boot = {
        enable = lib.mkDefault true;

        # Sized so every entry's own kernel and initrd fit a 512 MB PC ESP
        # and the ~500 MB Asahi ESP (uncompressed arm64 kernels, m1n1 copies).
        configurationLimit = lib.mkDefault (if cfg.platform == "apple-silicon" then 6 else 10);

        bootCounting.enable = lib.mkDefault true;

        # A command-line editor is an unauthenticated root shell.
        editor = lib.mkDefault false;
      };

      # Hold Space at start for the menu; `null` always shows it.
      timeout = lib.mkDefault 2;
    };
  };
}
