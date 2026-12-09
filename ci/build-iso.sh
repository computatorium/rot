#!/bin/sh
# Build the Rot live ISO from archiso's releng profile plus arch/iso.
# Requires root (mkarchiso) and the archiso package; run it in a VM or
# container if you do not want to build as root on your machine.
# Packages from ci/build-packages.sh are served from a local repository.
#
# usage: sudo ci/build-iso.sh [OUTDIR]
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-"$root/target/iso/out"}
work="$root/target/iso/work"
profile="$root/target/iso/profile"
repo="$root/target/iso/repo"
releng=/usr/share/archiso/configs/releng

[ "$(id -u)" -eq 0 ] || { echo "mkarchiso needs root" >&2; exit 1; }
[ -d "$releng" ] || { echo "install archiso first" >&2; exit 1; }
ls "$root"/target/pkg/rot/*.pkg.tar.zst >/dev/null 2>&1 \
  || { echo "run ci/build-packages.sh first" >&2; exit 1; }

get() { sed -n "s/^$1 = \"\(.*\)\"$/\1/p" "$root/arch/iso/overlay.toml"; }

rm -rf "$profile" "$repo" "$work"
cp -R "$releng" "$profile"
cp -R "$root/arch/iso/airootfs/." "$profile/airootfs/"

# Local repository with Rot's packages.
mkdir -p "$repo"
cp "$root"/target/pkg/rot/*.pkg.tar.zst "$repo/"
repo-add -q "$repo/rot.db.tar.gz" "$repo"/*.pkg.tar.zst
printf '\n[rot]\nSigLevel = Optional TrustAll\nServer = file://%s\n' "$repo" >> "$profile/pacman.conf"
# The same repository on the live medium, for rot-install's pacstrap.
mkdir -p "$profile/airootfs/opt/rot"
cp -R "$repo" "$profile/airootfs/opt/rot/repo"

# Identity.
sed -i \
  -e "s|^iso_name=.*|iso_name=\"$(get iso_name)\"|" \
  -e "s|^iso_label=.*|iso_label=\"$(get iso_label)\"|" \
  -e "s|^iso_publisher=.*|iso_publisher=\"$(get iso_publisher)\"|" \
  -e "s|^iso_application=.*|iso_application=\"$(get iso_application)\"|" \
  "$profile/profiledef.sh"

# Packages: releng's list plus the catalog profile.
rot="$root/target/release/rot"
[ -x "$rot" ] || (cd "$root" && cargo build --release -p rot)
groups=$(sed -n 's/^extra_groups = \[\(.*\)\]$/\1/p' "$root/arch/iso/overlay.toml" | tr -d '",')
with=""
for g in $groups; do with="$with --with $g"; done
# shellcheck disable=SC2086
"$rot" catalog resolve "$(get profile)" --platform pc --catalog "$root/arch/catalog.toml" $with \
  >> "$profile/packages.x86_64"
sed -n 's/^extra_packages = \[\(.*\)\]$/\1/p' "$root/arch/iso/overlay.toml" | tr -d '",' \
  | tr ' ' '\n' | sed '/^$/d' >> "$profile/packages.x86_64"
sort -u -o "$profile/packages.x86_64" "$profile/packages.x86_64"

mkarchiso -v -w "$work" -o "$out" "$profile"
