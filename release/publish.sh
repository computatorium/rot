#!/usr/bin/env bash
# Publish a built Rot release.
#
# Order matters: everything a user of the release needs is uploaded first,
# and the release reference (tag, and optionally the branch named in the
# release's flakeUrl) moves last, so a host that follows the reference never
# sees a release whose cache paths or images are missing.
#
#   1. verify the build results (checksums, one version, the current commit)
#   2. sign the Rot-built store paths and copy them to the Rot binary cache
#   3. copy images, manifest.json and SHA256SUMS to the release location
#   4. create and push the release tag (and branch)
#
# Configuration comes only from the environment; see docs/release.md.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: release/publish.sh [--dry-run] OUT-DIR

  OUT-DIR    the --out directory of release/build.sh (default there:
             release-out), containing <system>/{manifest,system,host}
  --dry-run  verify and show what would be uploaded and pushed, change nothing

Environment (all required unless marked optional):
  ROT_CACHE_URL           Nix store URI of the Rot binary cache to upload to
  ROT_CACHE_SIGNING_KEY   file with the cache's secret signing key
                          (from `nix key generate-secret`)
  ROT_RELEASE_DEST        rsync destination for release artifacts; a
                          directory named after the version is created in it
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

for tool in nix git jq rsync sha256sum; do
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

systems=()
manifests=()
for dir in "$out"/*/; do
  dir=${dir%/}
  [ -f "$dir/manifest/manifest.json" ] || continue
  for link in manifest system host; do
    [ -e "$dir/$link" ] || die "$dir/$link is missing; run release/build.sh again"
  done
  (cd "$dir/manifest" && sha256sum --quiet -c SHA256SUMS) || die "checksums do not match in $dir/manifest"
  systems+=("${dir##*/}")
  manifests+=("$dir/manifest/manifest.json")
done
[ "${#manifests[@]}" -gt 0 ] || die "no <system>/manifest/manifest.json in $out"

merged=$(jq -s '
  if (map({schema, name, version, flakeUrl, rev, narHash, lastModified, inputs}) | unique | length) != 1
  then error("the manifests belong to different releases")
  else (.[0] | del(.system, .images))
    + { systems: map(.system), images: [ .[] | .system as $s | .images[] | . + { system: $s } ] }
  end' "${manifests[@]}") || die "the manifests in $out do not describe one release"

version=$(jq -r .version <<<"$merged")
rev=$(jq -r .rev <<<"$merged")
flake_url=$(jq -r .flakeUrl <<<"$merged")
tag=v$version

[ "$rev" = "$head_rev" ] || die "the builds are from $rev but HEAD is $head_rev"
[ "$flake_url" != null ] || die "the manifests carry no flakeUrl"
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
trusted=$(nix_ eval --json .#lib.release.cache.trustedPublicKeys)
jq -e --arg k "$public_key" 'index($k) != null' <<<"$trusted" >/dev/null ||
  die "the public key of ROT_CACHE_SIGNING_KEY ($public_key) is not in release/release.nix cache.trustedPublicKeys"

echo "Rot $version ($rev), systems: ${systems[*]}"

# --- Staging: artifacts and the store paths to upload ----------------------

staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
mkdir "$staging/$version"
jq . <<<"$merged" >"$staging/$version/manifest.json"
for s in "${systems[@]}"; do
  while read -r _ file; do
    is_private_firmware "$file" && die "refusing to publish $file"
    [ ! -e "$staging/$version/$file" ] || die "two systems produced $file"
    ln -s "$(readlink -f "$out/$s/manifest/$file")" "$staging/$version/$file"
  done <"$out/$s/manifest/SHA256SUMS"
  cat "$out/$s/manifest/SHA256SUMS"
done | sort -k2 >"$staging/$version/SHA256SUMS"
(cd "$staging/$version" && sha256sum --quiet -c SHA256SUMS) || die "merged checksums do not verify"

roots=()
for s in "${systems[@]}"; do
  roots+=("$(readlink -f "$out/$s/system")" "$(readlink -f "$out/$s/host")")
done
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
  echo "Would copy to $ROT_RELEASE_DEST/$version/:"
  ls -1 "$staging/$version" | sed 's/^/  /'
  echo "Would create tag $tag at $rev and push it to $ROT_RELEASE_REMOTE${ROT_RELEASE_BRANCH:+, and advance branch $ROT_RELEASE_BRANCH}."
  exit 0
fi

# --- 2. Binary cache ---------------------------------------------------------

if [ "${#upload[@]}" -gt 0 ]; then
  nix_ store sign --key-file "$ROT_CACHE_SIGNING_KEY" "${upload[@]}"
  nix_ copy --to "$ROT_CACHE_URL" "${upload[@]}"
  echo "Copied ${#upload[@]} signed store paths to the Rot binary cache."
fi

# --- 3. Release artifacts ----------------------------------------------------

rsync -rtL --partial --human-readable --progress "$staging/$version" "$ROT_RELEASE_DEST/"
echo "Copied the release artifacts to $ROT_RELEASE_DEST/$version/."

# --- 4. Release reference (last) ---------------------------------------------

git tag -a "$tag" -m "Rot $version" "$rev"
git push "$ROT_RELEASE_REMOTE" "refs/tags/$tag"
if [ -n "${ROT_RELEASE_BRANCH:-}" ]; then
  # A plain push only fast-forwards; a diverged branch stops here.
  git push "$ROT_RELEASE_REMOTE" "$rev:refs/heads/$ROT_RELEASE_BRANCH"
fi
echo "Published Rot $version."
