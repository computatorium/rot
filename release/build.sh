#!/usr/bin/env bash
# Build the Rot release artifacts from a clean, committed checkout.
#
# For each requested platform this builds the installer image, the image's
# system and the reference host (their closures are what publish.sh pushes
# to the Rot binary cache), and the release manifest with checksums.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: release/build.sh [--out DIR] pc|apple|all

  pc     x86_64-linux: installer-pc, reference host `pc`
  apple  aarch64-linux: installer-apple, reference host `macbook-pro-m1`
         (needs an aarch64-linux builder: a native ARM64 machine or a remote
         builder, see release/builders.nix)
  all    both

  --out DIR  directory for the result links (default: ./release-out)

Result links, per system:
  DIR/<system>/installer   the installer ISO derivation
  DIR/<system>/system      the installer image's NixOS system
  DIR/<system>/host        the reference host's NixOS system
  DIR/<system>/manifest    manifest.json, SHA256SUMS and the image files
EOF
}

die() {
  echo "build.sh: $*" >&2
  exit 1
}

out=release-out
target=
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
    pc | apple | all)
      [ -z "$target" ] || die "only one target may be given"
      target=$1
      shift
      ;;
    *)
      usage >&2
      exit 2
      ;;
  esac
done
[ -n "$target" ] || {
  usage >&2
  exit 2
}

command -v nix >/dev/null || die "nix is not installed"
command -v git >/dev/null || die "git is not installed"
root=$(git rev-parse --show-toplevel 2>/dev/null) || die "not inside a Git repository"
cd "$root"
[ -f flake.nix ] && [ -f release/release.nix ] || die "$root is not the Rot repository"

nix_() { nix --extra-experimental-features 'nix-command flakes' "$@"; }

# Release images embed the commit (rot-install seeds host lock files with
# it), so the tree must be committed and clean, and the lock file present.
[ -f flake.lock ] || die "flake.lock is missing; run release/prepare.sh"
# Untracked files (such as the result links) are not part of a Git flake.
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "tracked files have uncommitted changes; commit them first"
flake_url=$(nix_ eval --raw .#lib.release.flakeUrl 2>/dev/null) ||
  die "release/release.nix has no flakeUrl; run release/prepare.sh"
version=$(nix_ eval --raw .#lib.release.version)
rev=$(git rev-parse HEAD)
echo "Building Rot $version ($rev), hosts follow $flake_url"

mkdir -p "$out"

build_system() {
  local system=$1 installer=$2 host=$3 dir="$out/$1"
  mkdir -p "$dir"
  echo
  echo "== $system =="
  nix_ build --print-build-logs \
    --out-link "$dir/installer" ".#packages.$system.$installer" \
    || die "building $installer for $system failed (for aarch64-linux: is an ARM64 builder configured?)"
  nix_ build --print-build-logs \
    --out-link "$dir/system" ".#nixosConfigurations.$installer.config.system.build.toplevel" \
    || die "building the $installer system failed"
  nix_ build --print-build-logs \
    --out-link "$dir/host" ".#nixosConfigurations.$host.config.system.build.toplevel" \
    || die "building reference host $host failed"
  nix_ build --print-build-logs \
    --out-link "$dir/manifest" ".#packages.$system.release-manifest" \
    || die "building the release manifest for $system failed"
  (cd "$dir/manifest" && sha256sum --quiet -c SHA256SUMS) || die "checksum verification failed for $system"
  echo "$system: $(readlink -f "$dir/manifest")"
  cat "$dir/manifest/SHA256SUMS"
}

case "$target" in
  pc) build_system x86_64-linux installer-pc pc ;;
  apple) build_system aarch64-linux installer-apple macbook-pro-m1 ;;
  all)
    build_system x86_64-linux installer-pc pc
    build_system aarch64-linux installer-apple macbook-pro-m1
    ;;
esac

echo
echo "Done. Publish with: release/publish.sh $out"
