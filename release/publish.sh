#!/usr/bin/env bash
# Publish a built Rot release.
#
# Order matters: each step only makes available what the steps before it
# already provide, so no user ever reaches a missing file or store path.
#
#   1. verify the build results: they are the current commit's release, and
#      checksums.json matches every file
#   2. sign the Rot-built store paths and copy them to the Rot binary cache
#   3. create and push the release tag (installed systems lock its commit)
#   4. copy the images and installer data to the site
#   5. copy the entry points: install, install.ps1, checksums.json and the
#      website built from them
#   6. advance the release branch, which moves installed hosts
#
# Configuration comes only from the environment; see docs/release.md.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: release/publish.sh [--dry-run] OUT-DIR

  OUT-DIR    the --out directory of release/build.sh (default there:
             release-out), containing release/ and closures/
  --dry-run  verify and show what would be uploaded and pushed, change nothing

Environment (all required unless marked optional):
  ROT_CACHE_URL           Nix store URI of the Rot binary cache to upload to
  ROT_CACHE_SIGNING_KEY   file with the cache's secret signing key
                          (from `nix key generate-secret`)
  ROT_RELEASE_DEST        rsync destination that the site URL
                          (release/release.nix siteUrl) serves
  ROT_RELEASE_REMOTE      Git remote that receives the release tag
  ROT_RELEASE_BRANCH      optional: branch on that remote to advance to the
                          release commit (the branch in release.nix flakeUrl)
  ROT_UPSTREAM_CACHE      optional: cache whose paths are not re-uploaded
                          (default https://cache.nixos.org)
EOF
}

die() {
  echo "publish.sh: $*" >&2
  exit 1
}

dry_run=0
out=
while [ "$#" -gt 0 ]; do
  case "$1" in
    -h | --help)
      usage
      exit 0
      ;;
    --dry-run)
      dry_run=1
      shift
      ;;
    -*)
      usage >&2
      exit 2
      ;;
    *)
      [ -z "$out" ] || die "only one OUT-DIR may be given"
      out=$1
      shift
      ;;
  esac
done
[ -n "$out" ] || {
  usage >&2
  exit 2
}
[ -d "$out" ] || die "$out is not a directory"
out=$(cd "$out" && pwd)

for var in ROT_CACHE_URL ROT_CACHE_SIGNING_KEY ROT_RELEASE_DEST ROT_RELEASE_REMOTE; do
  [ -n "${!var:-}" ] || die "$var is not set (see docs/release.md)"
done
upstream=${ROT_UPSTREAM_CACHE:-https://cache.nixos.org}
[ -r "$ROT_CACHE_SIGNING_KEY" ] || die "ROT_CACHE_SIGNING_KEY ($ROT_CACHE_SIGNING_KEY) is not readable"

for tool in nix git jq rsync sha256sum readlink; do
  command -v "$tool" >/dev/null || die "$tool is not installed"
done
nix_() { nix --extra-experimental-features 'nix-command flakes' "$@"; }

root=$(git rev-parse --show-toplevel 2>/dev/null) || die "not inside a Git repository"
cd "$root"
[ -f flake.nix ] && [ -f release/release.nix ] || die "$root is not the Rot repository"
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "tracked files have uncommitted changes"
git remote get-url "$ROT_RELEASE_REMOTE" >/dev/null 2>&1 || die "Git remote '$ROT_RELEASE_REMOTE' does not exist"
head_rev=$(git rev-parse HEAD)

# Apple's peripheral firmware is not redistributable. Rot loads it from the
# Mac's EFI system partition at boot, so it is never part of a closure or an
# image; anything that looks like it stops the release.
is_private_firmware() {
  case "$1" in
    *asahi-peripheral-firmware* | *firmware.cpio* | *vendorfw*) return 0 ;;
    *) return 1 ;;
  esac
}

# --- 1. Verify the build results -------------------------------------------

meta=$(nix_ eval --json .#lib.release) || die "cannot evaluate release/release.nix"
unset_values=$(jq -r '
  [ (if .flakeUrl == null then "flakeUrl (release/prepare.sh)" else empty end),
    (if .siteUrl == null then "siteUrl (release/prepare.sh)" else empty end),
    (if (.asahiInstaller | map(select(. == null)) | length) > 0
     then "asahiInstaller (release/pin-asahi-installer.sh)" else empty end) ]
  | join(", ")' <<<"$meta")
[ -z "$unset_values" ] || die "release/release.nix has no $unset_values; refusing to publish"
version=$(jq -r .version <<<"$meta")
flake_url=$(jq -r .flakeUrl <<<"$meta")
site_url=$(jq -r .siteUrl <<<"$meta")
tag=v$version

# The results must be exactly what this commit evaluates to.
same_build() {
  local link=$1 attr=$2 expected
  [ -e "$link" ] || die "$link is missing; run release/build.sh"
  expected=$(nix_ eval --raw ".#$attr.outPath") || die "cannot evaluate $attr"
  [ "$(readlink -f "$link")" = "$expected" ] ||
    die "$link is not the build of $attr at HEAD ($head_rev); run release/build.sh again"
}
release=$out/release
same_build "$release" packages.x86_64-linux.release
roots=()
for host in pc macbook-pro-m1 installer-pc installer-apple asahi-package; do
  same_build "$out/closures/$host" "nixosConfigurations.$host.config.system.build.toplevel"
  roots+=("$(readlink -f "$out/closures/$host")")
done

[ "$(jq -r .version "$release/checksums.json")" = "$version" ] ||
  die "$release/checksums.json is not for version $version"
files=()
while IFS= read -r name; do
  files+=("$name")
done < <(jq -r '.files | keys[]' "$release/checksums.json")
jq -r '.files | to_entries[] | "\(.value.sha256)  \(.key)"' "$release/checksums.json" |
  (cd "$release" && sha256sum --quiet -c -) || die "checksums do not match in $release"
for path in "$release"/*; do
  name=${path##*/}
  [ "$name" = checksums.json ] && continue
  jq -e --arg n "$name" '.files | has($n)' "$release/checksums.json" >/dev/null ||
    die "$name is not listed in checksums.json"
done

if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
  die "tag $tag already exists locally"
fi
if [ -n "$(git ls-remote --tags "$ROT_RELEASE_REMOTE" "refs/tags/$tag")" ]; then
  die "tag $tag already exists on $ROT_RELEASE_REMOTE"
fi
if [ -n "${ROT_RELEASE_BRANCH:-}" ]; then
  git check-ref-format --branch "$ROT_RELEASE_BRANCH" >/dev/null || die "invalid branch name '$ROT_RELEASE_BRANCH'"
  case "$flake_url" in
    *"$ROT_RELEASE_BRANCH"*) ;;
    *) echo "publish.sh: warning: flakeUrl $flake_url does not mention branch $ROT_RELEASE_BRANCH" >&2 ;;
  esac
fi

# The signing key must belong to a cache that installed systems trust;
# otherwise the uploaded paths would never be used.
public_key=$(nix_ key convert-secret-to-public <"$ROT_CACHE_SIGNING_KEY") || die "cannot read the signing key"
trusted=$(jq -c .cache.trustedPublicKeys <<<"$meta")
jq -e --arg k "$public_key" 'index($k) != null' <<<"$trusted" >/dev/null ||
  die "the public key of ROT_CACHE_SIGNING_KEY ($public_key) is not in release/release.nix cache.trustedPublicKeys"

echo "Rot $version ($head_rev), $site_url"

# --- Staging: website and the store paths to upload ------------------------

staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
website/build.sh --out "$staging/site" "$release" || die "building the website failed"

entry_points=(install install.ps1 checksums.json)
is_entry_point() {
  local e
  for e in "${entry_points[@]}"; do
    [ "$1" = "$e" ] && return 0
  done
  return 1
}
mkdir "$staging/files" "$staging/entry"
for name in "${files[@]}" checksums.json; do
  is_private_firmware "$name" && die "refusing to publish $name"
  if is_entry_point "$name"; then
    ln -s "$(readlink -f "$release/$name")" "$staging/entry/$name"
  else
    ln -s "$(readlink -f "$release/$name")" "$staging/files/$name"
  fi
done
[ -e "$staging/entry/install" ] || die "the release has no install script"

closure_list=$(nix_ path-info --recursive "${roots[@]}") || die "cannot list the release closures"
mapfile -t closure < <(sort -u <<<"$closure_list")
[ "${#closure[@]}" -gt 0 ] || die "empty closure"
for p in "${closure[@]}"; do
  is_private_firmware "$p" && die "refusing to publish: $p is private Apple firmware and must not be in any closure"
done

# Paths the upstream cache already serves keep its signatures; what remains
# is what Rot builds (Rot packages, theme trees, the Asahi kernel, m1n1,
# U-Boot, configuration files) and is signed with Rot's key. `nix copy`
# always copies whole closures, so dependencies of those paths that the Rot
# cache does not hold yet are uploaded too, with their upstream signatures.
# `nix path-info --json` reports missing paths as {"path": P, "valid": false}
# (array form) or P: null (object form).
upstream_json=$(nix_ path-info --json --store "$upstream" "${closure[@]}" 2>/dev/null) ||
  die "cannot query $upstream"
missing=$(jq -r '
  if type == "array" then .[] | select(.valid == false) | .path
  else to_entries[] | select(.value == null) | .key end' <<<"$upstream_json") ||
  die "unexpected answer from nix path-info --json"
upload=()
if [ -n "$missing" ]; then
  mapfile -t upload < <(sort -u <<<"$missing")
fi
echo "${#closure[@]} store paths in the release closures, ${#upload[@]} not in $upstream."

if [ "$dry_run" -eq 1 ]; then
  echo
  echo "Dry run. Would sign and copy to $ROT_CACHE_URL:"
  printf '  %s\n' "${upload[@]}"
  echo "Would create tag $tag at $head_rev and push it to $ROT_RELEASE_REMOTE."
  echo "Would copy to $ROT_RELEASE_DEST/, first:"
  (cd "$staging/files" && printf '  %s\n' *)
  echo "then:"
  (cd "$staging/entry" && printf '  %s\n' *)
  (cd "$staging/site" && printf '  %s\n' *)
  if [ -n "${ROT_RELEASE_BRANCH:-}" ]; then
    echo "Would advance branch $ROT_RELEASE_BRANCH on $ROT_RELEASE_REMOTE to $head_rev."
  fi
  exit 0
fi

# --- 2. Binary cache ---------------------------------------------------------

if [ "${#upload[@]}" -gt 0 ]; then
  nix_ store sign --key-file "$ROT_CACHE_SIGNING_KEY" "${upload[@]}"
  nix_ copy --to "$ROT_CACHE_URL" "${upload[@]}"
  echo "Copied ${#upload[@]} signed store paths to the Rot binary cache."
fi

# --- 3. Release tag ----------------------------------------------------------

git tag -a "$tag" -m "Rot $version" "$head_rev"
git push "$ROT_RELEASE_REMOTE" "refs/tags/$tag"

# --- 4. Images and installer data -------------------------------------------

sync_() { rsync -rtL --chmod=D755,F644 --partial --human-readable --progress "$@"; }
sync_ "$staging/files/" "$ROT_RELEASE_DEST/"
echo "Copied the release files to $ROT_RELEASE_DEST/."

# --- 5. Entry points and website ---------------------------------------------

sync_ "$staging/entry/" "$staging/site/" "$ROT_RELEASE_DEST/"
echo "Copied install, install.ps1, checksums.json and the website to $ROT_RELEASE_DEST/."

# --- 6. Release branch (last) ------------------------------------------------

if [ -n "${ROT_RELEASE_BRANCH:-}" ]; then
  # A plain push only fast-forwards; a diverged branch stops here.
  git push "$ROT_RELEASE_REMOTE" "$head_rev:refs/heads/$ROT_RELEASE_BRANCH"
fi
echo "Published Rot $version at $site_url."
