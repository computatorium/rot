#!/usr/bin/env bash
# Markdown summary of a boot test result directory.
set -u
out=${1:-result-test}
echo "### Boot test"
echo
if [ ! -d "$out" ]; then
  echo "No result: the test did not finish."
  exit 0
fi
[ -f "$out/boot-seconds" ] && echo "Boot to greeter: **$(cat "$out/boot-seconds") s**"
if [ -f "$out/doctor.json" ]; then
  echo
  echo "rot doctor: $(jq -r '.summary | "\(.passed) passed, \(.warnings) warnings, \(.failures) failures, \(.skipped) skipped"' "$out/doctor.json")"
  echo
  jq -r '.checks[] | select(.status == "fail" or .status == "warn") | "- \(.status) \(.area)/\(.name): \(.detail | split("\n")[0])"' "$out/doctor.json"
fi
echo
echo "Screenshots: $(cd "$out" && ls *.png 2>/dev/null | tr '\n' ' ')"
