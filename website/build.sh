#!/usr/bin/env bash
# Build the Rot website from a release directory, or a preview without one.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: website/build.sh [--out DIR] RELEASE-DIR
       website/build.sh [--out DIR] --preview

  RELEASE-DIR  directory holding checksums.json and every file it lists
  --preview    build without release data; the page shows placeholders
  --out DIR    output directory (default: website-out), replaced if present

The site URL comes from `siteUrl` in release/release.nix and must be set;
the version in checksums.json must equal `version` there.
EOF
}

die() {
  echo "website/build.sh: $*" >&2
  exit 1
}

out=website-out
release=
preview=0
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
if [ "$preview" -eq 1 ] && [ -n "$release" ]; then
  die "--preview takes no RELEASE-DIR"
fi
if [ "$preview" -eq 0 ] && [ -z "$release" ]; then
  usage >&2
  exit 2
fi

src=$(cd "$(dirname "$0")" && pwd -P)
page=$(<"$src/index.html")

# Replaces every <!--@NAME-->default<!--/@NAME--> slot with VALUE.
fill() {
  local name=$1 value=$2 open="<!--@$1-->" close="<!--/@$1-->"
  [[ "$page" == *"$open"* ]] || die "index.html has no slot '$name'"
  while [[ "$page" == *"$open"* ]]; do
    page=${page%%"$open"*}$value${page#*"$close"}
  done
}

keep_defaults() {
  local slot='<!--@([a-z]+)-->'
  while [[ "$page" =~ $slot ]]; do
    local name=${BASH_REMATCH[1]} rest
    rest=${page#*"<!--@$name-->"}
    fill "$name" "${rest%%"<!--/@$name-->"*}"
  done
}

if [ "$preview" -eq 1 ]; then
  keep_defaults
else
  for tool in jq nix-instantiate sha256sum; do
    command -v "$tool" >/dev/null || die "$tool is not installed"
  done
  [ -f "$release/checksums.json" ] || die "$release/checksums.json does not exist"

  meta=$(nix-instantiate --eval --strict --json "$src/../release/release.nix") ||
    die "cannot evaluate release/release.nix"
  site=$(jq -r '.siteUrl // empty' <<<"$meta")
  [ -n "$site" ] || die "release/release.nix has no siteUrl"
  site=${site%/}
  [[ "$site" =~ ^https://[A-Za-z0-9.-]+(:[0-9]+)?(/[A-Za-z0-9._~-]+)*$ ]] ||
    die "siteUrl '$site' is not a plain https URL"

  sums=$(jq -er --arg v "$(jq -r .version <<<"$meta")" '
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
  version=$(jq -r .version "$release/checksums.json")

  files=
  iso=
  while read -r name sha size; do
    [ -f "$release/$name" ] || die "$release/$name is listed in checksums.json but missing"
    [ "$(stat -L -c %s "$release/$name")" = "$size" ] || die "$name: size differs from checksums.json"
    [ "$(sha256sum <"$release/$name" | cut -d' ' -f1)" = "$sha" ] || die "$name: SHA-256 differs from checksums.json"
    case "$name" in *-pc-x86_64-linux.iso) iso=$name ;; esac
    human=$(jq -nr --argjson n "$size" '
      [[1e9, "GB"], [1e6, "MB"], [1e3, "kB"]] | map(select($n >= .[0])) | first
      | if . == null then "\($n) B"
        else ($n / .[0] * 10 | round / 10 | tostring | if test("\\.") then . else . + ".0" end) + " " + .[1] end')
    groups=$(sed -E 's/.{8}/<span>&<\/span>/g' <<<"$sha")
    files+="
      <li><a href=\"$site/$name\" download>$name</a><span class=\"size\">$human</span><code class=\"sha\" data-copy aria-label=\"Copy the SHA-256 of $name\">$groups</code></li>"
  done < <(sort -k1,1 <<<"$sums" | awk '{ print ($1 ~ /^rot-/ ? 0 : 1), $0 }' | sort -s -k1,1n | cut -d' ' -f2-)
  [ -n "$iso" ] || die "checksums.json lists no *-pc-x86_64-linux.iso"

  fill install "$site/install"
  fill version "Rot $version"
  fill files "$files"
  fill iso "$iso"
  windows=
  if grep -q '^install\.ps1 ' <<<"$sums"; then
    windows="<p class=\"alt\">On Windows, in PowerShell:</p><div class=\"cmd small\" data-copy><code>irm $site/install.ps1 | iex</code></div>"
  fi
  fill windows "$windows"
  [[ "$page" != *"<!--@"* ]] || die "index.html has a slot that build.sh does not fill"
fi

if [ -e "$out" ]; then
  [ -f "$out/index.html" ] || die "$out exists and is not an earlier build; remove it or choose another --out"
  case "$src/" in "$(cd "$out" && pwd -P)/"*) die "--out must not contain the website sources" ;; esac
  rm -rf "$out"
fi
mkdir -p "$out"
printf '%s\n' "$page" >"$out/index.html"
cp "$src/style.css" "$src/screenshot-desktop.png" "$out/"
echo "website/build.sh: wrote $out ($([ "$preview" -eq 1 ] && echo preview || echo "Rot $version, $site"))"
