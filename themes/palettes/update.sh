#!/usr/bin/env bash
# Regenerate schemes.json from tinted-theming/schemes at a given commit:
#
#   themes/palettes/update.sh <40-character commit hash>
#
# Needs git and python3. Writes schemes.json and LICENSE.tinted-theming next
# to this script; review the diff and commit both.
set -euo pipefail

if [ "$#" -ne 1 ] || ! [[ "$1" =~ ^[0-9a-f]{40}$ ]]; then
  echo "usage: $0 <full commit hash of https://github.com/tinted-theming/schemes>" >&2
  exit 2
fi
rev=$1
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

git -C "$work" init -q schemes
git -C "$work/schemes" fetch -q --depth 1 https://github.com/tinted-theming/schemes "$rev"
git -C "$work/schemes" -c advice.detachedHead=false checkout -q FETCH_HEAD

python3 -I "$here/generate.py" "$work/schemes" "$rev" >"$work/schemes.json"
python3 -I -c 'import json, sys; json.load(open(sys.argv[1]))' "$work/schemes.json"
install -m 0644 "$work/schemes/LICENSE" "$here/LICENSE.tinted-theming"
install -m 0644 "$work/schemes.json" "$here/schemes.json"
echo "schemes.json: $(grep -c '"id"' "$here/schemes.json") schemes from tinted-theming/schemes $rev"
