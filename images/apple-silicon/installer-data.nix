# installer_data.json for the Asahi installer, offering one OS: Rot.
#
# Format: asahi-installer src/main.py (choose_os, choose_ipsw) and
# src/osinstall.py (OSInstaller); field values follow the entries upstream
# publishes in AsahiLinux/asahi-installer-data. The package is named
# relative to REPO_BASE: the installer opens $REPO_BASE/os/<package>, a URL
# or a local file.
#
# The root partition's minimum size is computed from the image when this
# is built: the image rounded up to whole MiB plus room for the first
# configuration. The installer gives the root partition all space the user
# allocates beyond the minimum (`expand`), and the file system grows into
# it on the first start.
{
  lib,
  runCommand,
  jq,
  version,
  package,
  rootImage,
  rootImageName,
  espDir,
  icon,
  espVolumeId,
}:
let
  mib = 1024 * 1024;

  entry = {
    name = "Rot ${version}";
    default_os_name = "Rot";
    boot_object = "m1n1.bin";
    next_object = "m1n1/boot.bin";
    inherit package icon;
    # The OS firmware versions upstream offers for the current Asahi kernel
    # and device trees (the "UEFI environment only" entry of
    # asahi-installer-data for asahi-7.x). The installer picks the newest one
    # this Mac's system firmware allows.
    supported_fw = [
      "13.5"
      "14.8.3"
    ];
    partitions = [
      {
        name = "EFI";
        type = "EFI";
        # Holds the kernels and initrds of the boot menu's generations next
        # to the m1n1 payload and the peripheral firmware.
        size = "${toString (1024 * mib)}B";
        format = "fat";
        volume_id = espVolumeId;
        copy_firmware = true;
        copy_installer_data = true;
        source = espDir;
      }
      {
        name = "Root";
        type = "Linux";
        size = null;
        expand = true;
        image = rootImageName;
      }
    ];
  };
in
assert lib.assertMsg (builtins.match "0x[0-9a-f]{8}" espVolumeId != null)
  "installer-data: the ESP volume ID must be 0x followed by 8 lower-case hex digits, not ${espVolumeId}.";
runCommand "installer_data.json"
  {
    nativeBuildInputs = [ jq ];
    entryJson = builtins.toJSON entry;
    passAsFile = [ "entryJson" ];
    headroom = 4096 * mib;
  }
  ''
    size=$(stat -L -c %s ${rootImage})
    if [ "$size" -le 0 ] || [ $((size % 4096)) -ne 0 ]; then
      echo "installer-data: the root image is $size bytes; the Asahi installer needs a positive multiple of 4 KiB" >&2
      exit 1
    fi
    mib=${toString mib}
    root=$(( (size + mib - 1) / mib * mib + headroom ))
    jq --argjson root "$root" \
      '{os_list: [.partitions[1].size = "\($root)B"]}' \
      "$entryJsonPath" > "$out"
  ''
