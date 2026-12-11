# Fingerprint readers.
#
# fprintd is enabled per machine: rot-install writes
# `services.fprintd.enable = true;` to rot.nix when it finds a USB reader
# that libfprint supports, which also adds fingerprint login to PAM and the
# desktops' settings. Enabling it elsewhere would make every login and sudo
# ask a daemon about a reader that is not there.
#
# The list of supported readers (`vvvv:pppp` USB IDs) is generated from the
# udev hwdb of Nixpkgs' libfprint, so it always matches the driver that
# gets installed, and is placed at /etc/rot/fingerprint-readers where
# rot-install runs: the installer images and first-start images.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.rot.installer;

  readers = pkgs.runCommand "rot-fingerprint-readers" { } ''
    hwdb=${pkgs.libfprint}/lib/udev/hwdb.d/60-autosuspend-libfprint-2.hwdb
    sed -n -e '/^# Known unsupported devices/q' \
      -e 's/^usb:v\([0-9A-Fa-f]\{4\}\)p\([0-9A-Fa-f]\{4\}\)\*$/\1:\2/p' "$hwdb" |
      tr 'A-F' 'a-f' | sort -u >"$out"
    if [ ! -s "$out" ]; then
      echo "no supported readers found in $hwdb" >&2
      exit 1
    fi
  '';
in
{
  config = lib.mkIf (cfg.enable || cfg.firstBoot) {
    environment.etc."rot/fingerprint-readers".source = readers;
  };
}
