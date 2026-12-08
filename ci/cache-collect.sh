#!/usr/bin/env bash
# Rebuild the local binary cache from the paths in the given results'
# closures that cache.nixos.org does not have (what Rot itself built), and
# report whether it differs from the restored one.
set -euo pipefail
cache=$1
shift
new=$cache.new
rm -rf "$new"
mkdir -p "$cache" "$new"

roots=()
for r in "$@"; do [ -e "$r" ] && roots+=("$(readlink -f "$r")"); done
: > /tmp/own
if [ "${#roots[@]}" -gt 0 ]; then
  nix path-info -r "${roots[@]}" | sort -u > /tmp/closure
  nix-store --store https://cache.nixos.org --check-validity --print-invalid $(cat /tmp/closure) > /tmp/own || true
fi
echo "$(wc -l < /tmp/own) paths not on cache.nixos.org"
[ -s /tmp/own ] && xargs nix copy --to "file://$new?compression=zstd" < /tmp/own

names() { (cd "$1" && ls *.narinfo 2>/dev/null | sort); }
if [ -s /tmp/own ] && [ "$(names "$cache")" != "$(names "$new")" ]; then
  rm -rf "$cache"
  mv "$new" "$cache"
  du -sh "$cache"
  echo "changed=true" >> "$GITHUB_OUTPUT"
else
  rm -rf "$new"
  echo "changed=false" >> "$GITHUB_OUTPUT"
fi
