#!/bin/sh
# Build Rot's packages from the current commit with the release PKGBUILDs.
# Unprivileged; never installs anything. Output: target/pkg/<pkgbase>/*.pkg.tar.zst
set -eu
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
out="$root/target/pkg"
for dir in "$root"/arch/pkgbuilds/*/; do
  base=$(basename "$dir")
  ver=$(sed -n 's/^pkgver=//p' "$dir/PKGBUILD")
  work="$out/$base"
  rm -rf "$work" && mkdir -p "$work"
  cp "$dir/PKGBUILD" "$work/"
  git -C "$root" archive --format=tar.gz --prefix="$base-$ver/" -o "$work/$base-$ver.tar.gz" HEAD
  sum=$(sha256sum "$work/$base-$ver.tar.gz" | cut -d' ' -f1)
  sed -i "s/^sha256sums=.*/sha256sums=('$sum')/" "$work/PKGBUILD"
  (cd "$work" && makepkg --cleanbuild --force "$@")
done
