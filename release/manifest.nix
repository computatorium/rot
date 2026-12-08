# Release manifest for the installer images of one system.
#
#   nix build .#release-manifest
#   => result/manifest.json   release identity, input locks, image files
#      result/SHA256SUMS      `sha256sum -c` compatible checksums
#      result/<image file>    links to the images themselves
#
# flake.nix passes the images that build on the evaluating system
# (installer-pc on x86_64-linux, installer-apple on aarch64-linux).
# release/publish.sh merges the per-system manifests into one release.
# Checksums and sizes are computed from the built files, never written by
# hand.
{
  lib,
  stdenv,
  runCommand,
  jq,
  sourceInfo,
  images,
}:
let
  system = stdenv.hostPlatform.system;

  release = {
    schema = 1;
    name = "Rot";
    inherit system;
    inherit (sourceInfo)
      version
      flakeUrl
      rev
      narHash
      lastModified
      ;
    inputs = {
      nixpkgs = sourceInfo.nixpkgs;
      apple-silicon = sourceInfo.appleSilicon;
    };
  };

  addImages = lib.concatStrings (
    lib.mapAttrsToList (attribute: image: ''
      add_image ${lib.escapeShellArg attribute} ${image}
    '') images
  );
in
assert lib.assertMsg (images != { }) "release-manifest: no installer image builds on ${system}.";
assert lib.assertMsg (sourceInfo.flakeUrl != null)
  "release-manifest: release/release.nix has no flakeUrl; run release/prepare.sh first.";
assert lib.assertMsg (sourceInfo.rev != null)
  "release-manifest: the Rot source has no revision. Build releases from a clean Git commit.";
runCommand "rot-${sourceInfo.version}-release-manifest-${system}"
  {
    nativeBuildInputs = [ jq ];
    releaseJson = builtins.toJSON release;
    passAsFile = [ "releaseJson" ];
  }
  ''
    set -euo pipefail
    mkdir -p "$out"
    : > "$out/SHA256SUMS"
    : > images.jsonl

    # add_image ATTRIBUTE STORE-PATH: record every ISO the image derivation
    # declares in nix-support/hydra-build-products ("file iso <path>").
    add_image() {
      local attribute=$1 image=$2 kind type path file hash size found=0
      if [ ! -f "$image/nix-support/hydra-build-products" ]; then
        echo "release-manifest: $attribute ($image) declares no build products" >&2
        exit 1
      fi
      while read -r kind type path; do
        [ "$kind" = file ] && [ "$type" = iso ] || continue
        file=''${path##*/}
        if [ -z "$file" ] || [ ! -f "$path" ]; then
          echo "release-manifest: $attribute lists a missing image file: $path" >&2
          exit 1
        fi
        if [ -e "$out/$file" ]; then
          echo "release-manifest: duplicate image file name $file" >&2
          exit 1
        fi
        ln -s "$path" "$out/$file"
        hash=$(sha256sum "$path")
        hash=''${hash%% *}
        size=$(stat -L -c %s "$path")
        printf '%s  %s\n' "$hash" "$file" >> "$out/SHA256SUMS"
        jq -cn \
          --arg attribute "$attribute" \
          --arg file "$file" \
          --arg sha256 "$hash" \
          --argjson size "$size" \
          '{attribute: $attribute, file: $file, size: $size, sha256: $sha256}' >> images.jsonl
        found=1
      done < "$image/nix-support/hydra-build-products"
      if [ "$found" -ne 1 ]; then
        echo "release-manifest: $attribute ($image) produced no ISO file" >&2
        exit 1
      fi
    }

    ${addImages}

    jq -s --slurpfile release "$releaseJsonPath" \
      '$release[0] + {images: .}' images.jsonl > "$out/manifest.json"

    # Self-check: the checksums match the linked files.
    (cd "$out" && sha256sum --quiet -c SHA256SUMS)
  ''
