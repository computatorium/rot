#!/usr/bin/env bash
# Prepare the tree for a release: optionally set the published flake
# location in release/release.nix, then lock the flake inputs. The version
# is set by release/bump.sh.
#
# Run from anywhere inside the Rot repository. Review and commit the result;
# release/build.sh builds only from a clean commit.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: release/prepare.sh [FLAKE-URL]

  FLAKE-URL  flake reference that installed hosts follow: the published
             repository and the branch or tag of this release line, e.g.
             github:OWNER/REPO/BRANCH or git+https://HOST/PATH?ref=BRANCH;
             kept as it is in release/release.nix when not given

Writes `flakeUrl` into release/release.nix when given and runs
`nix flake lock`, which creates or completes flake.lock from the pinned
input revisions in flake.nix. Nothing is committed or pushed.
EOF
}

die() {
  echo "prepare.sh: $*" >&2
  exit 1
}

case "${1:-}" in
  -h | --help)
    usage
    exit 0
    ;;
  -*)
    usage >&2
    exit 2
    ;;
esac
[ "$#" -le 1 ] || {
  usage >&2
  exit 2
}
flake_url=${1:-}

if [ -n "$flake_url" ]; then
  case "$flake_url" in
    github:* | gitlab:* | sourcehut:* | git+https://* | git+ssh://* | https://* | tarball+https://*) ;;
    *) die "flake URL '$flake_url' does not name a published location (github:, gitlab:, sourcehut:, git+https://, git+ssh://, https://)" ;;
  esac
  [[ "$flake_url" =~ ^[A-Za-z0-9._~:/?\&=+@%,-]+$ ]] ||
    die "flake URL '$flake_url' contains characters that are not allowed in a flake reference here"
fi

command -v nix >/dev/null || die "nix is not installed"
command -v git >/dev/null || die "git is not installed"

root=$(git rev-parse --show-toplevel 2>/dev/null) || die "not inside a Git repository"
release_nix=$root/release/release.nix
[ -f "$root/flake.nix" ] && [ -f "$release_nix" ] || die "$root is not the Rot repository"

if [ -n "$flake_url" ]; then
  [ "$(grep -cE '^  flakeUrl = (null|"[^"]*");$' "$release_nix" || true)" -eq 1 ] ||
    die "release/release.nix: expected exactly one line '  flakeUrl = null;' or '  flakeUrl = \"...\";'"
  tmp=$(mktemp "$release_nix.XXXXXX")
  trap 'rm -f "$tmp"' EXIT
  # The URL was validated above: no '#' or newline; '&' and '\' are escaped.
  escaped=$(printf '%s' "$flake_url" | sed -e 's/[&\\]/\\&/g')
  sed -E "s#^  flakeUrl = (null|\"[^\"]*\");\$#  flakeUrl = \"$escaped\";#" "$release_nix" >"$tmp"
  grep -qxF "  flakeUrl = \"$flake_url\";" "$tmp" || die "failed to set flakeUrl"
  mv "$tmp" "$release_nix"
  trap - EXIT
fi
echo "release/release.nix: $(grep -E '^  (version|flakeUrl) = ' "$release_nix" | sed 's/^ *//' | paste -sd' ')"

cd "$root"
nix --extra-experimental-features 'nix-command flakes' flake lock
echo "flake.lock is up to date."

cat <<EOF

Next steps:
  release/pin-asahi-installer.sh     # once per Asahi installer release
  git diff release/release.nix flake.lock
  git commit -m "Prepare the release" release/release.nix flake.lock
  release/bump.sh VERSION            # docs/maintaining.md
EOF
