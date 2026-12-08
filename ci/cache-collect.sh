#!/usr/bin/env bash
# Rebuild the local binary cache from what Rot itself compiles: the paths in
# the given installables' closures that cache.nixos.org does not have (the
# Rust tools, the Asahi kernel). Images, VMs and configuration files are
# cheap to rebuild and are left out. Reports whether the cache changed.
set -euo pipefail
cache=$1
shift
new=$cache.new
rm -rf "$new"
mkdir -p "$cache" "$new"

# Only what this job already built: never build here.
nix build --no-link --print-out-paths --keep-going --option max-jobs 0 "$@" > /tmp/roots || true
: > /tmp/own
if [ -s /tmp/roots ]; then
  nix path-info -r $(cat /tmp/roots) | sort -u > /tmp/closure
  nix-store --store https://cache.nixos.org --check-validity --print-invalid $(cat /tmp/closure) > /tmp/own || true
fi
echo "$(wc -l < /tmp/own) paths not on cache.nixos.org:"
sed 's|^/nix/store/[a-z0-9]*-|  |' /tmp/own
[ -s /tmp/own ] && xargs nix copy --no-recursive --to "file://$new?compression=zstd" < /tmp/own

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
