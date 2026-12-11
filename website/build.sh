#!/usr/bin/env bash
# Build the Rot website folder from a release directory, or a preview without one.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: website/build.sh [--out DIR] [--with-images] RELEASE-DIR
       website/build.sh [--out DIR] --preview

  RELEASE-DIR    directory holding checksums.json, every file it lists and
                 the bootstrap template `install` (release/build.sh output)
  --with-images  put the .iso, .zip and .qcow2 images in the folder too, so
                 the site serves them itself; by default it links them to the
                 GitHub release of this version
  --preview      build without release data; the page shows placeholders
  --out DIR      output directory (default: website-out), replaced if present

The result is uploaded as it is to any PHP host: no settings, no address.
EOF
}

die() {
  echo "website/build.sh: $*" >&2
  exit 1
}

out=website-out
release=
preview=0
images=0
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
    --preview)
      preview=1
      shift
      ;;
    --with-images)
      images=1
      shift
      ;;
    -*)
      usage >&2
      exit 2
      ;;
    *)
      [ -z "$release" ] || die "only one RELEASE-DIR may be given"
      release=$1
      shift
      ;;
  esac
done
if [ "$preview" -eq 1 ] && { [ -n "$release" ] || [ "$images" -eq 1 ]; }; then
  die "--preview takes no RELEASE-DIR or --with-images"
fi
if [ "$preview" -eq 0 ] && [ -z "$release" ]; then
  usage >&2
  exit 2
fi

src=$(cd "$(dirname "$0")" && pwd -P)
if [ -e "$out" ]; then
  [ -f "$out/index.php" ] || die "$out exists and is not an earlier build; remove it or choose another --out"
  case "$src/" in "$(cd "$out" && pwd -P)/"*) die "--out must not contain the website sources" ;; esac
fi
mkdir -p "$(dirname "$out")"
stage=$(mktemp -d "$(dirname "$out")/.website-build.XXXXXX")
trap 'rm -rf "$stage"' EXIT
site=$stage/site
mkdir -p "$site/install"
cp "$src"/{index.php,rot.php,config.example.php,.htaccess,style.css,screenshot-desktop.png} "$site/"
cp "$src/install/index.php" "$site/install/"

if [ "$preview" -eq 0 ]; then
  for tool in jq nix-instantiate sha256sum; do
    command -v "$tool" >/dev/null || die "$tool is not installed"
  done
  [ -f "$release/checksums.json" ] || die "$release/checksums.json does not exist"
  [ -f "$release/install" ] || die "$release/install (the bootstrap template) does not exist"
  grep -q '@rot:site@' "$release/install" || die "$release/install is not a bootstrap template"

  meta=$(nix-instantiate --eval --strict --json "$src/../release/release.nix") ||
    die "cannot evaluate release/release.nix"
  version=$(jq -r .version <<<"$meta")
  repo=$(jq -r '.flakeUrl // "" | capture("^github:(?<r>[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)(/.*)?$").r' <<<"$meta")
  downloads=${repo:+https://github.com/$repo/releases/download/v$version}
  docs=${repo:+https://github.com/$repo/blob/v$version/docs}
  [ -n "$downloads" ] || [ "$images" -eq 1 ] ||
    die "flakeUrl in release/release.nix is not a github: reference, so no release assets can be linked; use --with-images"

  sums=$(jq -er --arg v "$version" '
    def fail(m): error("checksums.json: " + m);
    if (.version | type) != "string" then fail("version is missing")
    elif .version != $v then fail("version \(.version) is not release.nix version \($v)")
    elif (.files | type) != "object" or (.files | length) == 0 then fail("files is missing or empty")
    else . end
    | .files | to_entries[]
    | if (.key | test("^[A-Za-z0-9][A-Za-z0-9._+-]*$") | not) then fail("bad file name \(.key)")
      elif (.value.sha256 | type) != "string" or (.value.sha256 | test("^[0-9a-f]{64}$") | not)
        then fail("\(.key): sha256 is missing or not 64 hex digits")
      elif (.value.size | type) != "number" or .value.size < 1 or .value.size != (.value.size | floor)
        then fail("\(.key): size is missing or not a positive integer")
      else "\(.key) \(.value.sha256) \(.value.size)" end
  ' "$release/checksums.json") || die "$release/checksums.json is incomplete"
  grep -q -- '-pc-x86_64-linux\.iso ' <<<"$sums" || die "checksums.json lists no *-pc-x86_64-linux.iso"

  while read -r name sha size; do
    [ -f "$release/$name" ] || die "$release/$name is listed in checksums.json but missing"
    [ "$(stat -L -c %s "$release/$name")" = "$size" ] || die "$name: size differs from checksums.json"
    case "$name" in
      *.iso | *.zip | *.qcow2) [ "$images" -eq 1 ] || continue ;;
    esac
    [ "$(sha256sum <"$release/$name" | cut -d' ' -f1)" = "$sha" ] || die "$name: SHA-256 differs from checksums.json"
    cp -L "$release/$name" "$site/"
  done <<<"$sums"

  jq --arg d "$downloads" --arg docs "$docs" \
    'if $d == "" then . else .downloads = $d | .docs = $docs end' \
    "$release/checksums.json" >"$site/checksums.json"
  cp -L "$release/install" "$site/install/install.sh"
fi

chmod -R u+w,go+rX "$site"
rm -rf "$out"
mv "$site" "$out"
if [ "$preview" -eq 1 ]; then
  echo "website/build.sh: wrote $out (preview)"
else
  echo "website/build.sh: wrote $out (Rot $version$([ "$images" -eq 1 ] && echo ", with images"))"
fi
