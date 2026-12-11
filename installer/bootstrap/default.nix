# The one-command bootstrap, `curl -fsSL <site>/install | sh`: common.sh,
# macos.sh, linux.sh and main.sh under a header with this release's values.
# website/install/index.php fills in on every request
#
#   @rot:site@          the site's address, e.g. https://example.org/rot
#   @rot:url:<file>@    where <file> is downloaded from (the site or the
#                       GitHub release)
#
# so one build works wherever the site is uploaded; unfilled, it stops.
# `checksums` is the release's checksums.json (a file, a derivation output
# or the same data as an attribute set) and must list the PC ISO, the Apple
# Silicon zip and installer_data.json. A null release value stops the
# evaluation; missing or malformed checksums stop the build.
{
  pkgs,
  release,
  checksums,
}:
let
  inherit (pkgs) lib;

  need =
    name: value:
    if value == null then
      throw "installer/bootstrap: release.${name} is not set (null). The bootstrap embeds it; set it in release/release.nix before building a release."
    else
      value;

  version = need "version" (release.version or null);
  asahi = need "asahiInstaller" (release.asahiInstaller or null);
  asahiVersion = need "asahiInstaller.version" (asahi.version or null);
  asahiUrl = need "asahiInstaller.url" (asahi.url or null);
  asahiSha256 = need "asahiInstaller.sha256" (asahi.sha256 or null);

  matches = re: s: builtins.match re s != null;
  checked =
    name: re: value:
    if matches re value then
      value
    else
      throw "installer/bootstrap: ${name} has an unexpected form: ${value}";

  files = {
    PC_ISO = "rot-${version}-pc-x86_64-linux.iso";
    APPLE_ZIP = "rot-${version}-apple-silicon-aarch64-linux.zip";
    APPLE_DATA = "installer_data.json";
  };

  header = {
    ROT_VERSION = checked "release.version" "[0-9A-Za-z.+~-]+" version;
    ROT_SITE = "@rot:site@";
    ASAHI_INSTALLER_VERSION = checked "release.asahiInstaller.version" "[0-9A-Za-z.+~-]+" asahiVersion;
    ASAHI_INSTALLER_URL = checked "release.asahiInstaller.url" "https://[^' \"\\\\]+" asahiUrl;
    ASAHI_INSTALLER_SHA256 = checked "release.asahiInstaller.sha256" "[0-9a-f]{64}" asahiSha256;
  };

  checksumsFile =
    if lib.isAttrs checksums && !(lib.isDerivation checksums) then
      pkgs.writeText "checksums.json" (builtins.toJSON checksums)
    else
      checksums;

  assignments = lib.concatStrings (lib.mapAttrsToList (name: value: "${name}='${value}'\n") header);

  fileEntries = lib.concatStrings (
    lib.mapAttrsToList (key: file: "entry ${lib.escapeShellArg file} ${key}\n") files
  );
in
pkgs.runCommand "rot-${version}-bootstrap"
  {
    nativeBuildInputs = [
      pkgs.jq
      pkgs.dash
    ];
    inherit assignments;
    passAsFile = [ "assignments" ];
  }
  ''
    set -euo pipefail
    cs=${checksumsFile}
    got=$(jq -r '.version // empty' "$cs")
    if [ "$got" != ${lib.escapeShellArg version} ]; then
      echo "installer/bootstrap: checksums.json is for version '$got', not ${version}" >&2
      exit 1
    fi

    entry() {
      local sha size
      sha=$(jq -r --arg f "$1" '.files[$f].sha256 // empty' "$cs")
      size=$(jq -r --arg f "$1" '.files[$f].size // empty' "$cs")
      if ! [[ $sha =~ ^[0-9a-f]{64}$ ]]; then
        echo "installer/bootstrap: checksums.json has no valid sha256 for $1" >&2
        exit 1
      fi
      if ! [[ $size =~ ^[1-9][0-9]*$ ]]; then
        echo "installer/bootstrap: checksums.json has no valid size for $1" >&2
        exit 1
      fi
      printf "ROT_%s='%s'\nROT_%s_URL='@rot:url:%s@'\nROT_%s_SHA256='%s'\nROT_%s_SIZE='%s'\n" \
        "$2" "$1" "$2" "$1" "$2" "$sha" "$2" "$size"
    }

    mkdir -p "$out"
    {
      echo '#!/bin/sh'
      echo '# Rot ${version} installer: curl -fsSL @rot:site@/install | sh'
      echo '# Every download is checked against the SHA-256 values below.'
      cat "$assignmentsPath"
      ${fileEntries}
      cat <<'EOF'
    case $ROT_SITE in
      http://* | https://*) ;;
      *)
        echo "This is the template of the Rot installer. Run the command shown on the Rot website." >&2
        exit 1
        ;;
    esac
    EOF
      for part in ${./common.sh} ${./macos.sh} ${./linux.sh} ${./main.sh}; do
        echo
        grep -v '^# shellcheck shell=sh$' "$part"
      done
    } >"$out/install"

    dash -n "$out/install"
    bash --posix -n "$out/install"
  ''
