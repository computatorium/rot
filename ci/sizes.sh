#!/usr/bin/env bash
# Markdown summary of the built closures and images.
set -u
echo "### Sizes"
echo
echo "| Result | Size |"
echo "| --- | --- |"
if [ -e result-system ]; then
  echo "| System closure | $(nix path-info -Sh ./result-system | awk '{print $2, $3}') |"
fi
for iso in result-iso/iso/*.iso; do
  [ -e "$iso" ] || continue
  echo "| $(basename "$iso") | $(du -h --apparent-size "$iso" | cut -f1) |"
done
echo
for iso in result-iso/iso/*.iso; do
  [ -e "$iso" ] && echo "SHA256 \`$(sha256sum "$iso" | cut -d' ' -f1)\` $(basename "$iso")"
done
