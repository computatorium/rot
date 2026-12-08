# Restrained compatibility for foreign binaries.
#
# nix-ld installs a shim at the standard dynamic-loader path so that
# prebuilt programs (language toolchains' downloads, editor extensions,
# vendor tools) can start. It uses the upstream default library set and
# exposes it only through NIX_LD / NIX_LD_LIBRARY_PATH, which nix-ld itself
# reads; LD_LIBRARY_PATH is never set globally, so Nix-built programs are
# unaffected. Add libraries for a specific tool with
# `programs.nix-ld.libraries`, or prefer a project shell / FHS wrapper.
#
# Flatpak, AppImage and x86-64 translation are separate optional groups.
{
  config,
  lib,
  ...
}:
{
  config = lib.mkIf (!config.rot.installer.enable) {
    programs.nix-ld.enable = lib.mkDefault true;
  };
}
