#!/usr/bin/env bash
# Build a Rot release from a clean, committed checkout.
#
# Builds every release file (release/default.nix) with its checksums, the
# website folder from them (website/build.sh), and the NixOS systems whose
# closures publish.sh pushes to the Rot binary cache. Needs builders for
# x86_64-linux and aarch64-linux (see release/builders.nix).
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: release/build.sh [--out DIR] [--with-images]

  --out DIR      directory for the results (default: ./release-out)
  --with-images  put the images into DIR/site too, for a host that may serve
                 them; by default the site links them to the GitHub release

Results:
  DIR/release            every release file, checksums.json and the
                         bootstrap template
  DIR/site               the website folder: upload it as it is
  DIR/github             the GitHub release assets (links into DIR/release)
  DIR/closures/<name>    systems whose closures go to the binary cache:
                         pc, macbook-pro-m1 (reference hosts),
                         installer-pc, installer-apple, asahi-package
EOF
}

die() {
  echo "build.sh: $*" >&2
  exit 1
}

out=release-out
site_args=()
while [ "$#" -gt 0 ]; do
  case "$1" in
    -h | --help)
      usage
      exit 0
      ;;
    --out)
      [ "$#" -ge 2 ] || die "--out needs a directory"
      out=$2
      shift 2
      ;;
    --with-images)
      site_args+=(--with-images)
      shift
      ;;
    *)
      usage >&2
      exit 2
      ;;
  esac
done

for tool in nix git jq sha256sum; do
  command -v "$tool" >/dev/null || die "$tool is not installed"
done
root=$(git rev-parse --show-toplevel 2>/dev/null) || die "not inside a Git repository"
cd "$root"
[ -f flake.nix ] && [ -f release/release.nix ] || die "$root is not the Rot repository"

nix_() { nix --extra-experimental-features 'nix-command flakes' "$@"; }

# Release files embed the commit (rot-install seeds host lock files with
# it), so the tree must be committed and clean, and the lock file present.
[ -f flake.lock ] || die "flake.lock is missing; run release/prepare.sh"
# Untracked files (such as the result links) are not part of a Git flake.
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "tracked files have uncommitted changes; commit them first"
release/bump.sh --check >/dev/null || exit 1

meta=$(nix_ eval --json .#lib.release) || die "cannot evaluate release/release.nix"
missing=$(jq -r '
  [ (if .flakeUrl == null then "flakeUrl (release/prepare.sh)" else empty end),
    (if (.asahiInstaller | map(select(. == null)) | length) > 0
     then "asahiInstaller (release/pin-asahi-installer.sh)" else empty end) ]
  | join(", ")' <<<"$meta")
[ -z "$missing" ] || die "release/release.nix has no $missing"
version=$(jq -r .version <<<"$meta")
echo "Building Rot $version ($(git rev-parse HEAD))"

mkdir -p "$out/closures"

build() {
  local link=$1 attr=$2
  echo
  echo "== $attr"
  nix_ build --print-build-logs --out-link "$out/$link" ".#$attr" ||
    die "building $attr failed (for aarch64-linux: is an ARM64 builder configured?)"
}

build release packages.x86_64-linux.release
for host in pc macbook-pro-m1 installer-pc installer-apple asahi-package; do
  build "closures/$host" "nixosConfigurations.$host.config.system.build.toplevel"
done

website/build.sh ${site_args[@]+"${site_args[@]}"} --out "$out/site" "$out/release" || die "building the website failed"

rm -rf "$out/github"
mkdir "$out/github"
while IFS= read -r name; do
  ln -s "$(readlink -f "$out/release/$name")" "$out/github/$name"
done < <(jq -r '.files | keys[]' "$out/release/checksums.json")

echo
jq -r '.files | to_entries[] | "\(.value.sha256)  \(.value.size)  \(.key)"' "$out/release/checksums.json"
echo
echo "Done. Publish with: release/publish.sh $out"
