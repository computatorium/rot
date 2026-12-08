#!/usr/bin/env bash
# Markdown summary of what this job built and tested.
set -u
echo "| Result | Size |"
echo "| --- | --- |"
for r in result result-[0-9]*; do
  [ -e "$r" ] || continue
  p=$(readlink -f "$r")
  echo "| ${p#/nix/store/*-} closure | $(nix path-info -Sh "$p" | awk '{print $2, $3}') |"
done
for iso in result-iso/iso/*.iso; do
  [ -e "$iso" ] || continue
  echo "| $(basename "$iso") | $(du -h --apparent-size "$iso" | cut -f1) |"
  iso_sum="SHA256 \`$(sha256sum "$iso" | cut -d' ' -f1)\`"
done
echo
[ -n "${iso_sum:-}" ] && echo "$iso_sum"
out=result-test
[ -d "$out" ] || exit 0
echo
[ -f "$out/boot-seconds" ] && echo "Boot to greeter: **$(cat "$out/boot-seconds") s**"
if [ -f "$out/doctor.json" ]; then
  echo
  echo "rot doctor: $(jq -r '.summary | "\(.passed) passed, \(.warnings) warnings, \(.failures) failures, \(.skipped) skipped"' "$out/doctor.json")"
  jq -r '.checks[] | select(.status == "fail" or .status == "warn") | "- \(.status) \(.area)/\(.name): \(.detail | split("\n")[0])"' "$out/doctor.json"
fi
