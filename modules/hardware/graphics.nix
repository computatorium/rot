# "Safe graphics" boot entry (rot.boot.safeGraphics, on by default on PCs).
#
# After every boot loader installation, systemd-boot's entry for the
# default generation is copied to loader/entries/rot-safe-graphics.conf
# with `nomodeset` added: the kernel then keeps the firmware framebuffer
# (simpledrm) and loads no GPU driver, which gets a desktop or at least a
# console onto the screen when a GPU driver fails. The entry reuses the
# default generation's kernel and initrd on the ESP, sorts after the
# generations and has no boot counter, so it is never chosen automatically.
# When the option is off, the file is removed at the next installation.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot;
  sdBoot = config.boot.loader.systemd-boot;
  bootMount =
    if sdBoot.xbootldrMountPoint != null then
      sdBoot.xbootldrMountPoint
    else
      config.boot.loader.efi.efiSysMountPoint;
  enable = if cfg.boot.safeGraphics then "1" else "0";

  entry = pkgs.writeShellApplication {
    name = "rot-safe-graphics-entry";
    runtimeInputs = [
      pkgs.coreutils
      pkgs.gawk
      pkgs.gnused
    ];
    text = ''
      entries=$1/loader/entries
      toplevel=$2
      enable=$3
      target=$entries/rot-safe-graphics.conf

      if [ "$enable" != 1 ]; then
        rm -f "$target"
        exit 0
      fi

      source=$(awk -v want="init=$toplevel/init" \
        '$1 == "options" && $2 == want { print FILENAME; exit }' "$entries"/nixos-*.conf 2>/dev/null || true)
      if [ -z "$source" ]; then
        echo "rot: no boot entry for $toplevel; removing the safe graphics entry" >&2
        rm -f "$target"
        exit 0
      fi

      tmp=$target.tmp
      sed -e 's/^title .*/& (safe graphics)/' \
        -e 's/^options .*/& nomodeset/' \
        -e '/^sort-key /d' "$source" >"$tmp"
      echo "sort-key rot-safe-graphics" >>"$tmp"
      sync "$tmp"
      mv -f "$tmp" "$target"
    '';
  };
in
{
  config = lib.mkIf (sdBoot.enable && !cfg.installer.enable) {
    boot.loader.systemd-boot.extraInstallCommands = ''
      ${lib.getExe entry} ${lib.escapeShellArg bootMount} "$1" ${enable}
    '';
  };
}
