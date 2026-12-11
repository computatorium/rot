#!/usr/bin/env bash
# Start a Rot version: set it in release/release.nix and turn the notes
# under "## [Unreleased]" in CHANGELOG.md into its dated section, then run
# the flake check. Nothing is committed, tagged or pushed; the script
# prints those steps. docs/maintaining.md describes the whole workflow.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: release/bump.sh [--no-check] VERSION
       release/bump.sh --check

  VERSION     MAJOR.MINOR.PATCH[-PRERELEASE], newer than the version in
              release/release.nix, or equal to it for that version's first
              release (CHANGELOG.md has no section for it yet)
  --no-check  skip `nix flake check`
  --check     change nothing; verify that CHANGELOG.md has a dated section
              with a headline for the version in release/release.nix

CHANGELOG.md must have notes under "## [Unreleased]" that start with a
one-sentence headline paragraph: it becomes the update notification.
EOF
}

die() {
  echo "bump.sh: $*" >&2
  exit 1
}

check=0
only_check=0
version=
while [ "$#" -gt 0 ]; do
  case "$1" in
    -h | --help)
      usage
      exit 0
      ;;
    --check) only_check=1 ;;
    --no-check) check=1 ;;
    -*)
      usage >&2
      exit 2
      ;;
    *)
      [ -z "$version" ] || {
        usage >&2
        exit 2
      }
      version=$1
      ;;
  esac
  shift
done
if [ "$only_check" -eq 1 ] && { [ -n "$version" ] || [ "$check" -eq 1 ]; }; then
  usage >&2
  exit 2
fi
if [ "$only_check" -eq 0 ] && [ -z "$version" ]; then
  usage >&2
  exit 2
fi

root=$(git rev-parse --show-toplevel 2>/dev/null) || root=$(cd "$(dirname "$0")/.." && pwd)
release_nix=$root/release/release.nix
changelog=$root/CHANGELOG.md
[ -f "$root/flake.nix" ] && [ -f "$release_nix" ] || die "$root is not the Rot repository"
[ -f "$changelog" ] || die "$changelog does not exist"

semver='^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'
[ "$(grep -cE '^  version = "[^"]*";$' "$release_nix" || true)" -eq 1 ] ||
  die "release/release.nix: expected exactly one line '  version = \"...\";'"
current=$(sed -nE 's/^  version = "([^"]*)";$/\1/p' "$release_nix")
[[ "$current" =~ $semver ]] || die "release/release.nix: version '$current' is not MAJOR.MINOR.PATCH[-PRERELEASE]"

# Prints the headline of the section of file $1 whose heading line starts
# with $2, or nothing. HTML comments are skipped; the headline is the first
# paragraph, which must come before any list or subheading.
headline() {
  HEADING=$2 awk '
    /^<!--/ { comment = 1 }
    comment { if (/-->/) comment = 0; next }
    /^## / { if (found) exit; if (index($0, ENVIRON["HEADING"]) == 1) found = 1; next }
    /^# / { if (found) exit; next }
    !found { next }
    /^[[:space:]]*$/ { if (text != "") exit; next }
    /^[[:space:]]*([-*+>|`#]|[0-9]+\. )/ { exit }
    { text = text (text == "" ? "" : " ") $0 }
    END { if (text != "") print text }
  ' "$1"
}

quote_ere() { printf '%s' "$1" | sed -e 's/[][\.*^$+?(){}|/]/\\&/g'; }

if [ "$only_check" -eq 1 ]; then
  v=$(quote_ere "$current")
  grep -qE "^## \[$v\] - [0-9]{4}-[0-9]{2}-[0-9]{2}$" "$changelog" ||
    die "CHANGELOG.md has no section '## [$current] - YYYY-MM-DD' for the version in release/release.nix; run release/bump.sh $current"
  title=$(headline "$changelog" "## [$current] - ")
  [ -n "$title" ] ||
    die "CHANGELOG.md: the section for $current does not start with a headline paragraph"
  echo "CHANGELOG.md has a section for $current: $title"
  exit 0
fi

[[ "$version" =~ $semver ]] || die "version '$version' is not of the form MAJOR.MINOR.PATCH[-PRERELEASE]"
[ "${#version}" -le 20 ] || die "version '$version' is longer than 20 characters (ISO volume labels are limited to 32)"

# Semantic version order: 0 when $1 < $2, 1 otherwise. A pre-release sorts
# before its release; pre-release identifiers compare as sort -V does.
older() {
  local a=${1%%-*} b=${2%%-*} ap='' bp=''
  [ "$a" = "$1" ] || ap=${1#*-}
  [ "$b" = "$2" ] || bp=${2#*-}
  if [ "$a" != "$b" ]; then
    [ "$(printf '%s\n%s\n' "$a" "$b" | sort -V | head -n1)" = "$a" ]
    return
  fi
  [ -n "$ap" ] && [ -z "$bp" ] && return 0
  [ -n "$ap" ] && [ -n "$bp" ] && [ "$ap" != "$bp" ] &&
    [ "$(printf '%s\n%s\n' "$ap" "$bp" | sort -V | head -n1)" = "$ap" ]
}

v=$(quote_ere "$version")
if grep -qE "^## \[$v\]" "$changelog"; then
  die "CHANGELOG.md already has a section for $version"
fi
if [ "$version" != "$current" ] && ! older "$current" "$version"; then
  die "$version is not newer than the current version $current"
fi
grep -qxF '## [Unreleased]' "$changelog" ||
  die "CHANGELOG.md has no '## [Unreleased]' line; add one above the newest version"
title=$(headline "$changelog" "## [Unreleased]")
[ -n "$title" ] || die "CHANGELOG.md: write the notes for $version under '## [Unreleased]' first, starting with a one-sentence headline paragraph (docs/maintaining.md)"

today=$(date -u +%Y-%m-%d)
tmp_changelog=$(mktemp "$changelog.XXXXXX")
tmp_release=$(mktemp "$release_nix.XXXXXX")
trap 'rm -f "$tmp_changelog" "$tmp_release"' EXIT

awk -v heading="## [$version] - $today" '
  !done && $0 == "## [Unreleased]" { print; print ""; print heading; print ""; done = 1; skip = 1; next }
  skip && /^[[:space:]]*$/ { next }
  { skip = 0; print }
' "$changelog" >"$tmp_changelog"
sed -E "s/^  version = \"[^\"]*\";\$/  version = \"$version\";/" "$release_nix" >"$tmp_release"
grep -qxF "  version = \"$version\";" "$tmp_release" || die "failed to set the version in release/release.nix"
[ "$(headline "$tmp_changelog" "## [$version] - ")" = "$title" ] &&
  [ -z "$(headline "$tmp_changelog" "## [Unreleased]")" ] ||
  die "failed to write the CHANGELOG.md section for $version"
mv "$tmp_changelog" "$changelog"
mv "$tmp_release" "$release_nix"
trap - EXIT

if [ "$version" = "$current" ]; then
  echo "release/release.nix: version $version (unchanged)"
else
  echo "release/release.nix: version $current -> $version"
fi
echo "CHANGELOG.md: [$version] - $today: $title"

if [ "$check" -eq 0 ]; then
  command -v nix >/dev/null || die "nix is not installed; run the flake check elsewhere, or pass --no-check"
  echo "Running the flake check (what CI runs)..."
  (cd "$root" && nix --extra-experimental-features 'nix-command flakes' flake check --no-build --all-systems)
fi

flake_url=$(sed -nE 's/^  flakeUrl = "([^"]*)";$/\1/p' "$release_nix")

cat <<EOF

Nixpkgs: flake.nix pins one nixos-26.11 revision. To ship newer packages and
security fixes with this version, move the pin now, before the commit
(docs/maintaining.md, "Moving Nixpkgs").

Next steps (docs/maintaining.md):
  git diff                           # review release/release.nix and CHANGELOG.md
  git commit -am "Rot $version"
  git push origin HEAD:rot-$version  # a branch of its own: CI checks it there
  release/build.sh                   # once CI is green
  release/publish.sh release-out     # binary cache, then the GitHub release step

Installed machines follow ${flake_url:-flakeUrl in release/release.nix}
(its default branch unless it names one) and see $version once this commit
is there, so push it there last: git push origin HEAD:<that branch>
EOF
