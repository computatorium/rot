# The files of a Rot release, all served from <siteUrl>/:
#
#   rot-<v>-pc-x86_64-linux.iso                       PC installer (USB stick, in-place source)
#   rot-<v>-apple-silicon-aarch64-linux.zip           Asahi installer package
#   installer_data.json                               its Asahi installer data
#   rot-<v>-apple-silicon-recovery-aarch64-linux.iso  Apple Silicon recovery media
#   install, install.ps1                              bootstrap scripts (installer/bootstrap)
#   checksums.json                                    SHA-256 and size of every file above
#
# The bootstrap scripts embed the checksums of the images; checksums.json
# lists every file including the scripts, and the website build
# (website/build.sh) prints it. Building needs both systems: the PC ISO
# builds on x86_64-linux, the Apple Silicon files on aarch64-linux.
{
  lib,
  pkgs,
  linkFarm,
  runCommand,
  callPackage,
  release,
  sourceInfo,
  installerPc,
  installerApple,
  asahiPackage,
  bootstrap,
}:
let
  inherit (release) version;

  missing =
    lib.optional (release.flakeUrl == null) "flakeUrl (release/prepare.sh)"
    ++ lib.optional (release.siteUrl == null) "siteUrl (release/prepare.sh)"
    ++ lib.optional (lib.any (v: v == null) (lib.attrValues release.asahiInstaller))
      "asahiInstaller (release/pin-asahi-installer.sh)";

  iso = configuration: {
    name = configuration.config.image.fileName;
    path = "${configuration.config.system.build.isoImage}/${configuration.config.image.filePath}";
  };

  images = linkFarm "rot-${version}-images" [
    (iso installerPc)
    (iso installerApple)
    {
      name = asahiPackage.fileName;
      path = "${asahiPackage}/${asahiPackage.fileName}";
    }
    {
      name = "installer_data.json";
      path = "${asahiPackage}/installer_data.json";
    }
  ];

  checksumsOf = dirs: callPackage ./checksums.nix { inherit version dirs; };

  scripts = bootstrap {
    inherit pkgs release;
    checksums = checksumsOf [ images ];
  };

  checksums = checksumsOf [
    images
    scripts
  ];
  problems =
    missing
    ++ lib.optional (sourceInfo.rev == null) "a clean Git commit (the source has no revision)";
in
if problems != [ ] then
  runCommand "rot-${version}-release-incomplete" { } ''
    echo "A Rot release needs:" >&2
    ${lib.concatMapStrings (p: "echo ${lib.escapeShellArg "  ${p}"} >&2
") problems}
    echo "See docs/release.md." >&2
    exit 1
  ''
else
runCommand "rot-${version}-release" { nativeBuildInputs = [ pkgs.jq ]; } ''
  mkdir -p $out
  for dir in ${images} ${scripts}; do
    for path in "$dir"/*; do
      if [ -f "$path" ]; then
        ln -s "$(readlink -f "$path")" "$out/''${path##*/}"
      fi
    done
  done
  cp ${checksums} $out/checksums.json
  jq -r '.files | to_entries[] | "\(.value.sha256)  \(.key)"' $out/checksums.json > sums
  (cd $out && sha256sum --quiet -c "$NIX_BUILD_TOP/sums")
  [ "$(jq '.files | length' $out/checksums.json)" -eq "$(find $out -mindepth 1 ! -name checksums.json | wc -l)" ]
''
