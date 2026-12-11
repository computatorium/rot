# checksums.json for a set of release files:
#
#   { "version": "<version>",
#     "files": { "<file name>": { "sha256": "<hex>", "size": <bytes> } } }
#
# Every regular file at the top level of the given directories is listed
# (links are followed); file names must be unique across them. Each file is
# a release download under its own name: a GitHub release asset, and on the
# website when uploaded there. Values are computed from the built files,
# never written by hand.
{
  lib,
  runCommand,
  jq,
  version,
  dirs,
}:
runCommand "rot-${version}-checksums.json" { nativeBuildInputs = [ jq ]; } ''
  : > entries
  for dir in ${lib.escapeShellArgs dirs}; do
    for path in "$dir"/*; do
      [ -f "$path" ] || continue
      name=''${path##*/}
      if ! [[ "$name" =~ ^[A-Za-z0-9][A-Za-z0-9._+-]*$ ]]; then
        echo "checksums: $name is not a plain file name" >&2
        exit 1
      fi
      sha256=$(sha256sum < "$path")
      jq -cn \
        --arg name "$name" \
        --arg sha256 "''${sha256%% *}" \
        --argjson size "$(stat -L -c %s "$path")" \
        '{key: $name, value: {sha256: $sha256, size: $size}}' >> entries
    done
  done
  jq -s -S --arg version ${lib.escapeShellArg version} '
    if length == 0 then error("no files")
    elif (map(.key) | unique | length) != length then error("duplicate file names")
    else {version: $version, files: from_entries} end' entries > "$out"
''
