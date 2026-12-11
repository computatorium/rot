#!/usr/bin/env bash
# Publish a built Rot release.
#
#   1. verify the build results: they are the current commit's release with
#      its dated CHANGELOG.md section, checksums.json matches every file, the
#      website folder belongs to them, and nothing private is among them
#   2. when release/release.nix names a binary cache: sign the Rot-built
#      store paths and copy them there
#   3. print the two remaining steps, done by hand in this order: create the
#      GitHub release with its files, then upload the website folder
#
# See docs/release.md.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: release/publish.sh [--dry-run] OUT-DIR

  OUT-DIR    the --out directory of release/build.sh (default there:
             release-out)
  --dry-run  verify and show what would be uploaded to the binary cache,
             change nothing

Environment, needed only when release/release.nix lists a cache key:
  ROT_CACHE_URL           Nix store URI of the Rot binary cache to upload to
  ROT_CACHE_SIGNING_KEY   file with the cache's secret signing key
                          (from `nix key generate-secret`)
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

for tool in nix git jq sha256sum readlink cmp; do
  command -v "$tool" >/dev/null || die "$tool is not installed"
done
nix_() { nix --extra-experimental-features 'nix-command flakes' "$@"; }

root=$(git rev-parse --show-toplevel 2>/dev/null) || die "not inside a Git repository"
cd "$root"
[ -f flake.nix ] && [ -f release/release.nix ] || die "$root is not the Rot repository"
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "tracked files have uncommitted changes"
head_rev=$(git rev-parse HEAD)
release/bump.sh --check >/dev/null || exit 1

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
    (if (.asahiInstaller | map(select(. == null)) | length) > 0
     then "asahiInstaller (release/pin-asahi-installer.sh)" else empty end) ]
  | join(", ")' <<<"$meta")
[ -z "$unset_values" ] || die "release/release.nix has no $unset_values; refusing to publish"
version=$(jq -r .version <<<"$meta")
repo=$(jq -r '.flakeUrl | capture("^github:(?<r>[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)(/.*)?$").r // empty' <<<"$meta")
tag=v$version

same_build() {
  local link=$1 attr=$2 expected
  [ -e "$link" ] || die "$link is missing; run release/build.sh"
  expected=$(nix_ eval --raw ".#$attr.outPath") || die "cannot evaluate $attr"
  [ "$(readlink -f "$link")" = "$expected" ] ||
    die "$link is not the build of $attr at HEAD ($head_rev); run release/build.sh again"
}
release=$out/release
site=$out/site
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
  is_private_firmware "$name" && die "refusing to publish $name"
  [ -e "$out/github/$name" ] || die "$out/github/$name is missing; run release/build.sh again"
  files+=("$out/github/$name")
done < <(jq -r '.files | keys[]' "$release/checksums.json")
jq -r '.files | to_entries[] | "\(.value.sha256)  \(.key)"' "$release/checksums.json" |
  (cd "$out/github" && sha256sum --quiet -c -) || die "checksums do not match in $out/github"

[ -f "$site/index.php" ] || die "$site is not a website folder; run release/build.sh again"
[ "$(jq -cS 'del(.downloads, .docs)' "$site/checksums.json")" = "$(jq -cS . "$release/checksums.json")" ] ||
  die "$site is not the website of this release; run release/build.sh again"
cmp -s "$site/install/install.sh" "$release/install" ||
  die "$site has another installer than this release; run release/build.sh again"
if [ -z "$repo" ]; then
  for f in "${files[@]}"; do
    name=${f##*/}
    [ -f "$site/$name" ] || die "flakeUrl is not on GitHub, so $site must hold $name; run release/build.sh --with-images"
  done
fi

closure_list=$(nix_ path-info --recursive "${roots[@]}") || die "cannot list the release closures"
mapfile -t closure < <(sort -u <<<"$closure_list")
[ "${#closure[@]}" -gt 0 ] || die "empty closure"
for p in "${closure[@]}"; do
  is_private_firmware "$p" && die "refusing to publish: $p is private Apple firmware and must not be in any closure"
done

echo "Rot $version ($head_rev) verified."

# --- 2. Binary cache ---------------------------------------------------------

# Paths the upstream cache already serves keep its signatures; what remains
# is what Rot builds (Rot packages, theme trees, the Asahi kernel, m1n1,
# U-Boot, configuration files) and is signed with Rot's key. `nix copy`
# always copies whole closures, so dependencies of those paths that the Rot
# cache does not hold yet are uploaded too, with their upstream signatures.
if [ "$(jq '.cache.trustedPublicKeys | length' <<<"$meta")" -eq 0 ]; then
  echo "release/release.nix names no binary cache; installed systems build Rot's own paths themselves."
else
  for var in ROT_CACHE_URL ROT_CACHE_SIGNING_KEY; do
    [ -n "${!var:-}" ] || die "$var is not set (see docs/release.md)"
  done
  [ -r "$ROT_CACHE_SIGNING_KEY" ] || die "ROT_CACHE_SIGNING_KEY ($ROT_CACHE_SIGNING_KEY) is not readable"
  public_key=$(nix_ key convert-secret-to-public <"$ROT_CACHE_SIGNING_KEY") || die "cannot read the signing key"
  jq -e --arg k "$public_key" '.cache.trustedPublicKeys | index($k) != null' <<<"$meta" >/dev/null ||
    die "the public key of ROT_CACHE_SIGNING_KEY ($public_key) is not in release/release.nix cache.trustedPublicKeys"

  upstream=${ROT_UPSTREAM_CACHE:-https://cache.nixos.org}
  # `nix path-info --json` reports missing paths as {"path": P, "valid": false}
  # (array form) or P: null (object form).
  upstream_json=$(nix_ path-info --json --store "$upstream" "${closure[@]}" 2>/dev/null) ||
    die "cannot query $upstream"
  missing=$(jq -r '
    if type == "array" then .[] | select(.valid == false) | .path
    else to_entries[] | select(.value == null) | .key end' <<<"$upstream_json") ||
    die "unexpected answer from nix path-info --json"
  upload=()
  [ -z "$missing" ] || mapfile -t upload < <(sort -u <<<"$missing")
  echo "${#closure[@]} store paths in the release closures, ${#upload[@]} not in $upstream."

  if [ "$dry_run" -eq 1 ]; then
    echo "Dry run. Would sign and copy to $ROT_CACHE_URL:"
    printf '  %s\n' "${upload[@]}"
  elif [ "${#upload[@]}" -gt 0 ]; then
    nix_ store sign --key-file "$ROT_CACHE_SIGNING_KEY" "${upload[@]}"
    nix_ copy --to "$ROT_CACHE_URL" "${upload[@]}"
    echo "Copied ${#upload[@]} signed store paths to the Rot binary cache."
  fi
fi

# --- 3. The two steps by hand ------------------------------------------------

echo
echo "Two steps remain, in this order."
echo
if [ -n "$repo" ]; then
  echo "1. Create the GitHub release $tag with its files (commit $head_rev must"
  echo "   be on GitHub already). The website links every file it does not hold"
  echo "   to this release:"
  echo
  printf '   gh release create %q --repo %q --target %q --title %q --generate-notes' \
    "$tag" "$repo" "$head_rev" "Rot $version"
  printf ' \\\n     %q' "${files[@]}"
  echo
else
  echo "1. Tag commit $head_rev as $tag where the repository is published."
fi
echo
echo "2. Upload the website: drag everything in"
echo "     $site/"
echo "   (including the hidden .htaccess) into the folder your web host serves,"
echo "   replacing the previous release's files; keep your config.php if you"
echo "   made one. The page then shows the install command with its own address."
