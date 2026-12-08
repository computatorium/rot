#!/usr/bin/env bash
# Turn the CI checkout into a test release: lock the flake inputs and, while
# release/release.nix has no published location yet, point it at this
# repository. The result is committed locally (never pushed) so the flake
# has a revision, as release builds require.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

nix flake lock

if grep -qE '^  flakeUrl = null;$' release/release.nix; then
  url="github:${GITHUB_REPOSITORY:-computatorium/rot}"
  echo "::notice file=release/release.nix::flakeUrl is null; CI builds with flakeUrl = \"$url\""
  sed -i "s|^  flakeUrl = null;\$|  flakeUrl = \"$url\";|" release/release.nix
fi

if [ -n "$(git status --porcelain)" ]; then
  git add -A
  git -c user.name="Rot CI" -c user.email="ci@invalid" commit -q -m "CI test release"
fi
git log -1 --format='CI source: %H %s'
