# Console-only profile: no display server, compositor, display manager,
# portals or audio stack. Users log in on the kernel virtual consoles through
# the standard getty (agetty), with NetworkManager's `nmtui` for networking
# and the base system's editor, Nix tools, diagnostics and local help.
#
# Nothing is forbidden: additional graphical sessions can still be composed
# through ordinary NixOS options; this profile only adds none itself.
# Appearance switching (`rot theme`) has no console adapter, so
# rot.session.themeApply stays null and /etc/rot/theme-apply is not
# installed; console fonts and the boot splash belong to the base and
# appearance modules.
{
  config,
  lib,
  ...
}:
let
  cfg = config.rot;
in
{
  config = lib.mkIf (cfg.desktop == "console") (
    lib.mkMerge [
      {
        # Boot to the text login unless another module adds a graphical
        # session deliberately.
        systemd.defaultUnit = lib.mkDefault "multi-user.target";
      }

      (lib.mkIf (!cfg.installer.enable) {
        # Shown above every getty login prompt (merged with NixOS's own lines).
        services.getty.helpLine = ''
          Rot console: `rot --help` manages this system, `nmtui` configures networking.
        '';
      })
    ]
  );
}
