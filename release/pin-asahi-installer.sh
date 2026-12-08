#!/usr/bin/env bash
# Pin the Asahi installer release that Rot's Mac bootstrap downloads.
#
# Downloads the release tarball from the Asahi Linux CDN (the location
# asahi-installer's own scripts/bootstrap-prod.sh uses), checks that it is
# the requested version, and writes its version, URL and SHA-256 into
# release/release.nix. Review and commit the result.
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: release/pin-asahi-installer.sh [VERSION]

  VERSION  an asahi-installer release as published on the CDN, e.g. v0.9.2
           (default: the CDN's current release, read from
           https://cdn.asahilinux.org/installer/latest)

Writes `asahiInstaller = { version; url; sha256; }` in release/release.nix.
USAGE
}

die() {
  echo "pin-asahi-installer.sh: $*" >&2
  exit 1
}

case "${1:-}" in
  -h | --help)
    usage
    exit 0
    ;;
esac
[ "$#" -le 1 ] || {
  usage >&2
  exit 2
}

base=https://cdn.asahilinux.org/installer
for tool in curl tar sha256sum git; do
  command -v "$tool" >/dev/null || die "$tool is not installed"
done

version=${1:-$(curl -fsSL --proto '=https' "$base/latest")} || die "cannot read $base/latest"
[[ "$version" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] ||
  die "'$version' is not an asahi-installer release version like v0.9.2"
url=$base/installer-$version.tar.gz

root=$(git rev-parse --show-toplevel 2>/dev/null) || die "not inside a Git repository"
release_nix=$root/release/release.nix
[ -f "$root/flake.nix" ] && [ -f "$release_nix" ] || die "$root is not the Rot repository"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl -fSL --proto '=https' -o "$work/installer.tar.gz" "$url" || die "cannot download $url"
mkdir "$work/x"
tar -xzf "$work/installer.tar.gz" -C "$work/x" ./version.tag ./install.sh ./main.py ||
  die "$url is not an asahi-installer release (version.tag, install.sh, main.py missing)"
[ "$(cat "$work/x/version.tag")" = "$version" ] ||
  die "$url contains version $(cat "$work/x/version.tag"), not $version"
sha256=$(sha256sum <"$work/installer.tar.gz")
sha256=${sha256%% *}

start='^  asahiInstaller = \{$'
[ "$(grep -cE "$start" "$release_nix" || true)" -eq 1 ] ||
  die "release/release.nix: expected exactly one line '  asahiInstaller = {'"
awk -v version="$version" -v url="$url" -v sha256="$sha256" '
  /^  asahiInstaller = \{$/ {
    print
    print "    version = \"" version "\";"
    print "    url = \"" url "\";"
    print "    sha256 = \"" sha256 "\";"
    skip = 1
    next
  }
  skip && /^  \};$/ { skip = 0 }
  !skip
' "$release_nix" >"$work/release.nix"
grep -qxF "    sha256 = \"$sha256\";" "$work/release.nix" || die "failed to update release/release.nix"
cp "$work/release.nix" "$release_nix"

echo "release/release.nix: asahiInstaller = $version"
echo "  $url"
echo "  sha256 $sha256"
