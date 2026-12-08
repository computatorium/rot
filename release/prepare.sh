#!/usr/bin/env bash
# Prepare a Rot release: set the version, the published flake location and
# the site URL in release/release.nix, then lock the flake inputs.
#
# Run from anywhere inside the Rot repository. Review and commit the result;
# release/build.sh builds only from a clean commit.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: release/prepare.sh VERSION FLAKE-URL SITE-URL

  VERSION    release version, e.g. 0.1.0 or 0.2.0-rc.1
  FLAKE-URL  flake reference that installed hosts follow: the published
             repository and the branch or tag of this release line, e.g.
             github:OWNER/REPO/BRANCH or git+https://HOST/PATH?ref=BRANCH
  SITE-URL   https URL, without a trailing slash, that serves the release
             files and the website, e.g. https://HOST or https://HOST/PATH

Writes `version`, `flakeUrl` and `siteUrl` into release/release.nix and
runs `nix flake lock`, which creates or completes flake.lock from the
pinned input revisions in flake.nix. Nothing is committed or pushed.
EOF
}

die() {
  echo "prepare.sh: $*" >&2
  exit 1
}

if [ "$#" -eq 1 ] && { [ "$1" = -h ] || [ "$1" = --help ]; }; then
  usage
  exit 0
fi
if [ "$#" -ne 3 ]; then
  usage >&2
  exit 2
fi

version=$1
flake_url=$2
site_url=$3

# The version becomes part of image file names and the ISO volume label.
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] ||
  die "version '$version' is not of the form MAJOR.MINOR.PATCH[-PRERELEASE]"
[ "${#version}" -le 20 ] ||
  die "version '$version' is longer than 20 characters (ISO volume labels are limited to 32)"

# A flake reference to a published location: a known scheme, no characters
# that would need escaping inside a Nix string, no whitespace.
case "$flake_url" in
  github:* | gitlab:* | sourcehut:* | git+https://* | git+ssh://* | https://* | tarball+https://*) ;;
  *) die "flake URL '$flake_url' does not name a published location (github:, gitlab:, sourcehut:, git+https://, git+ssh://, https://)" ;;
esac
[[ "$flake_url" =~ ^[A-Za-z0-9._~:/?\&=+@%,-]+$ ]] ||
  die "flake URL '$flake_url' contains characters that are not allowed in a flake reference here"

# The same form website/build.sh accepts: the URL is embedded in the
# bootstrap scripts and the website.
[[ "$site_url" =~ ^https://[A-Za-z0-9.-]+(:[0-9]+)?(/[A-Za-z0-9._~-]+)*$ ]] ||
  die "site URL '$site_url' is not a plain https URL without a trailing slash"

command -v nix >/dev/null || die "nix is not installed"
command -v git >/dev/null || die "git is not installed"

root=$(git rev-parse --show-toplevel 2>/dev/null) || die "not inside a Git repository"
release_nix=$root/release/release.nix
[ -f "$root/flake.nix" ] && [ -f "$release_nix" ] || die "$root is not the Rot repository"

# Each setting must appear exactly once as a single line.
count() { grep -cE "$1" "$release_nix" || true; }
[ "$(count '^  version = "[^"]*";$')" -eq 1 ] ||
  die "release/release.nix: expected exactly one line '  version = \"...\";'"
[ "$(count '^  flakeUrl = (null|"[^"]*");$')" -eq 1 ] ||
  die "release/release.nix: expected exactly one line '  flakeUrl = null;' or '  flakeUrl = \"...\";'"
[ "$(count '^  siteUrl = (null|"[^"]*");$')" -eq 1 ] ||
  die "release/release.nix: expected exactly one line '  siteUrl = null;' or '  siteUrl = \"...\";'"

tmp=$(mktemp "$release_nix.XXXXXX")
trap 'rm -f "$tmp"' EXIT

# All values were validated above and contain no '#' or newline; '&' and
# '\' are escaped for the replacement.
sed_escape() { printf '%s' "$1" | sed -e 's/[&\\]/\\&/g'; }
sed \
  -e "s#^  version = \"[^\"]*\";\$#  version = \"$(sed_escape "$version")\";#" \
  -e "s#^  flakeUrl = \(null\|\"[^\"]*\"\);\$#  flakeUrl = \"$(sed_escape "$flake_url")\";#" \
  -e "s#^  siteUrl = \(null\|\"[^\"]*\"\);\$#  siteUrl = \"$(sed_escape "$site_url")\";#" \
  "$release_nix" >"$tmp"

grep -qxF "  version = \"$version\";" "$tmp" || die "failed to set version"
grep -qxF "  flakeUrl = \"$flake_url\";" "$tmp" || die "failed to set flakeUrl"
grep -qxF "  siteUrl = \"$site_url\";" "$tmp" || die "failed to set siteUrl"
mv "$tmp" "$release_nix"
trap - EXIT

echo "release/release.nix: version = \"$version\", flakeUrl = \"$flake_url\", siteUrl = \"$site_url\""

cd "$root"
nix --extra-experimental-features 'nix-command flakes' flake lock
echo "flake.lock is up to date."

cat <<EOF

Next steps:
  release/pin-asahi-installer.sh     # once per Asahi installer release
  git diff release/release.nix flake.lock
  git commit -m "Release $version" release/release.nix flake.lock
  release/build.sh
EOF
