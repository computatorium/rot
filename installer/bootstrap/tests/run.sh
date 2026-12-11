#!/usr/bin/env bash
# Runs the bootstrap against fake machines: every program that looks at or
# writes to disks is replaced by a stand-in that prints recorded output or
# writes to a file. Nothing touches real disks.
#
#   bash installer/bootstrap/tests/run.sh       (shellcheck from PATH, if any)
#   SHELLCHECK=/path/to/shellcheck bash installer/bootstrap/tests/run.sh
#
# The Linux part reads /sys, /proc and /etc/os-release under ROT_TEST_ROOT
# when it is set; the tests point it at a fake tree.
# Stand-in programs are written in single quotes on purpose.
# shellcheck disable=SC2016
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
src=$(dirname "$here")
tmp=$(mktemp -d)
trap '[ -n "${KEEP:-}" ] || rm -rf "$tmp"' EXIT
fails=0

# Every program that changes disks, partitions or firmware variables comes
# after a machine's own stand-ins and before the real one in PATH, and only
# fails, so a scenario that lacks a stand-in cannot reach a real disk.
for c in sfdisk sgdisk wipefs partx mount umount efibootmgr blockdev ntfsresize e2fsck resize2fs \
  mkfs.vfat mkfs.ext4 cryptsetup parted dd diskutil bless; do
  mkdir -p "$tmp/guard"
  printf '#!/bin/sh\necho "%s: no stand-in in this test" >&2\nexit 99\n' "$c" >"$tmp/guard/$c"
  chmod +x "$tmp/guard/$c"
done

zero64=$(printf '%064d' 0)
iso_bytes=$((4 * 1048576))
head -c "$iso_bytes" /dev/urandom >"$tmp/image.iso"
iso_sha=$(sha256sum "$tmp/image.iso" | cut -d' ' -f1)

{
  echo '#!/bin/sh'
  cat <<EOF
ROT_VERSION='0.1.0'
ROT_SITE='https://rot.test'
ROT_PC_ISO='rot-0.1.0-pc-x86_64-linux.iso'
ROT_PC_ISO_URL='https://assets.rot.test/rot-0.1.0-pc-x86_64-linux.iso'
ROT_PC_ISO_SHA256='$iso_sha'
ROT_PC_ISO_SIZE='$iso_bytes'
ROT_APPLE_ZIP='rot-0.1.0-apple-silicon-aarch64-linux.zip'
ROT_APPLE_ZIP_URL='https://assets.rot.test/rot-0.1.0-apple-silicon-aarch64-linux.zip'
ROT_APPLE_ZIP_SHA256='$zero64'
ROT_APPLE_ZIP_SIZE='2500000000'
ROT_APPLE_DATA='installer_data.json'
ROT_APPLE_DATA_URL='https://rot.test/installer_data.json'
ROT_APPLE_DATA_SHA256='$zero64'
ROT_APPLE_DATA_SIZE='3000'
ASAHI_INSTALLER_VERSION='v0.9.2'
ASAHI_INSTALLER_URL='https://asahi.test/installer-v0.9.2.tar.gz'
ASAHI_INSTALLER_SHA256='$zero64'
EOF
  for p in common.sh macos.sh linux.sh main.sh; do
    echo
    grep -v '^# shellcheck shell=sh$' "$src/$p"
  done
} >"$tmp/install"

check() {
  local name=$1 out=$2
  shift 2
  local ok=1 pat
  for pat in "$@"; do
    if [[ $pat == !* ]]; then
      if grep -qF -- "${pat#!}" "$out"; then
        echo "  $name: unexpected: ${pat#!}"
        ok=0
      fi
    elif ! grep -qF -- "$pat" "$out"; then
      echo "  $name: missing: $pat"
      ok=0
    fi
  done
  if [ "$ok" = 1 ]; then
    echo "ok   $name"
  else
    echo "FAIL $name"
    sed 's/^/     | /' "$out"
    fails=$((fails + 1))
  fi
}

file_is() { # name file content
  if [ "$(cat "$2" 2>/dev/null)" = "$3" ]; then
    echo "ok   $1"
  else
    echo "FAIL $1: $2 holds '$(cat "$2" 2>/dev/null)'"
    fails=$((fails + 1))
  fi
}

gone() { # name path...
  local name=$1 p
  shift
  for p; do
    if [ -e "$p" ]; then
      echo "FAIL $name: $p is still there"
      fails=$((fails + 1))
      return
    fi
  done
  echo "ok   $name"
}

shim() {
  mkdir -p "$1"
  printf '#!/bin/sh\n%s\n' "$3" >"$1/$2"
  chmod +x "$1/$2"
}

if command -v "${SHELLCHECK:-shellcheck}" >/dev/null 2>&1; then
  sc=${SHELLCHECK:-shellcheck}
  awk "/^LX_NS_SCRIPT='/{f=1; next} f && /^'\$/{exit} f" "$tmp/install" >"$tmp/ns.sh"
  if "$sc" -s sh "$tmp/install" && "$sc" -s dash "$tmp/install" && "$sc" -s sh "$tmp/ns.sh" && "$sc" "$here/run.sh"; then
    echo "ok   shellcheck (sh, dash, namespace script, these tests)"
  else
    echo "FAIL shellcheck"
    fails=$((fails + 1))
  fi
else
  echo "skip shellcheck (not installed)"
fi
for shell in dash bash; do
  if command -v "$shell" >/dev/null 2>&1; then
    if "$shell" -n "$tmp/install"; then
      echo "ok   $shell -n"
    else
      echo "FAIL $shell -n"
      fails=$((fails + 1))
    fi
  fi
done

# ---------------------------------------------------------------- Linux PCs

# linux_machine DIR: common stand-ins; the lsblk/sfdisk/... fixtures are
# files in DIR/fx named after the command and device.
linux_machine() {
  local m=$1 b=$1/bin
  mkdir -p "$m/fx" "$m/root/sys/firmware/efi/efivars" "$m/root/sys/class/dmi/id" "$m/root/etc" "$m/root/sys/class/power_supply/AC"
  printf '\006\000\000\000\000' >"$m/root/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-e3d3e7e3a3e9"
  echo LENOVO >"$m/root/sys/class/dmi/id/sys_vendor"
  echo 21CF0012US >"$m/root/sys/class/dmi/id/product_name"
  echo 'PRETTY_NAME="Ubuntu 26.04 LTS"' >"$m/root/etc/os-release"
  echo Mains >"$m/root/sys/class/power_supply/AC/type"
  echo 1 >"$m/root/sys/class/power_supply/AC/online"
  shim "$b" uname 'case $1 in -s) echo Linux ;; -m) echo x86_64 ;; *) echo Linux ;; esac'
  shim "$b" id 'case $1 in -u) echo 0 ;; *) /usr/bin/id "$@" ;; esac'
  shim "$b" lsblk "cat '$m/fx/lsblk'"
  shim "$b" sfdisk "if [ \"\$1\" = -d ]; then d=\${2##*/}; [ -f '$m/fx/sfdisk.'\$d ] && cat '$m/fx/sfdisk.'\$d; exit; fi; echo \"sfdisk \$*\" >>'$m/log'; case \" \$* \" in *' -N '*) cat >>'$m/log' ;; esac"
  shim "$b" findmnt "for a; do :; done; grep -qx -- \"\$a\" '$m/fx/mounted' 2>/dev/null"
  shim "$b" blkid 'exit 2'
  shim "$b" ntfsresize "case \" \$* \" in *' --info '*) ;; *) echo \"ntfsresize \$* <\$(cat)\" >>'$m/log'; exit 0 ;; esac; for d; do :; done; d=\${d##*/}; cat '$m/fx/ntfsresize.'\$d; exit \$(cat '$m/fx/ntfsresize.'\$d.status 2>/dev/null || echo 0)"
  shim "$b" dumpe2fs "d=\${2##*/}; cat '$m/fx/dumpe2fs.'\$d"
  shim "$b" resize2fs "[ \"\$1\" = -P ] || { echo \"resize2fs \$*\" >>'$m/log'; exit 0; }; d=\${2##*/}; cat '$m/fx/resize2fs.'\$d"
  shim "$b" curl "echo 'curl must not run in this test' >&2; exit 99"
  : >"$m/fx/mounted"
}

lsblk_disk() { # name size rm tran hotplug model serial
  printf 'NAME="%s" PKNAME="" TYPE="disk" SIZE="%s" RM="%s" RO="0" TRAN="%s" HOTPLUG="%s" MODEL="%s" SERIAL="%s" PTTYPE="gpt" PARTTYPE="" FSTYPE="" LABEL="" PARTLABEL="" MOUNTPOINT=""\n' "$@"
}
lsblk_part() { # name parent size parttype fstype label partlabel mountpoint [partuuid]
  printf 'NAME="%s" PKNAME="%s" TYPE="part" SIZE="%s" RM="0" RO="0" TRAN="" HOTPLUG="0" MODEL="" SERIAL="" PTTYPE="gpt" PARTTYPE="%s" PARTUUID="%s" FSTYPE="%s" LABEL="%s" PARTLABEL="%s" MOUNTPOINT="%s"\n' \
    "$1" "$2" "$3" "$4" "${9:-}" "$5" "$6" "$7" "$8"
}

# sfdisk_dump DISK LASTLBA then "name start size type" lines on stdin
sfdisk_dump() {
  printf 'label: gpt\nlabel-id: 0B8E5F0C-1C3B-4C8B-9A3B-5E2B0E9B1D11\ndevice: /dev/%s\nunit: sectors\nfirst-lba: 34\nlast-lba: %s\nsector-size: 512\n\n' "$1" "$2"
  while read -r n s z t; do
    printf '/dev/%s : start=%12s, size=%12s, type=%s, uuid=00000000-0000-0000-0000-000000000000\n' "$n" "$s" "$z" "$t"
  done
}

ESP=c12a7328-f81f-11d2-ba4b-00a0c93ec93b
MSR=e3c9e316-0b5c-4db8-817d-f92df00215ae
BDP=ebd0a0a2-b9e5-4433-87c0-68b6b72699c7
WRE=de94bba4-06d1-4d40-a16a-bfd50179d6ac
LNX=0fc63daf-8483-4772-8e79-3d69d8477de4

run_linux() { # dir name args...
  local m=$1 name=$2
  shift 2
  NO_COLOR=1 PATH="$m/bin:$tmp/guard:$PATH" ROT_TEST_ROOT="$m/root" HOME="$m/home" sh "$tmp/install" "$@" >"$m/out" 2>&1 || true
}

# 1. Windows beside free space, started from an Ubuntu live USB.
m=$tmp/pc-windows-free
linux_machine "$m"
{
  lsblk_disk nvme0n1 512110190592 0 nvme 0 "Samsung SSD 980 PRO 512GB" S5GXNX0R1
  lsblk_part nvme0n1p1 nvme0n1 104857600 $ESP vfat SYSTEM "EFI system partition" ""
  lsblk_part nvme0n1p2 nvme0n1 16777216 $MSR "" "" "Microsoft reserved partition" ""
  lsblk_part nvme0n1p3 nvme0n1 300000000000 $BDP ntfs Windows "Basic data partition" ""
  lsblk_part nvme0n1p4 nvme0n1 680525824 $WRE ntfs "" "" ""
  lsblk_disk sda 32010928128 1 usb 1 "SanDisk Ultra" 4C530001
  printf 'NAME="sda1" PKNAME="sda" TYPE="part" SIZE="5000000000" RM="1" RO="0" TRAN="" HOTPLUG="1" MODEL="" SERIAL="" PTTYPE="dos" PARTTYPE="0x0" FSTYPE="iso9660" LABEL="Ubuntu 26.04 LTS amd64" PARTLABEL="" MOUNTPOINT="/cdrom"\n'
} >"$m/fx/lsblk"
sfdisk_dump nvme0n1 1000215182 >"$m/fx/sfdisk.nvme0n1" <<EOF
nvme0n1p1 2048 204800 C12A7328-F81F-11D2-BA4B-00A0C93EC93B
nvme0n1p2 206848 32768 E3C9E316-0B5C-4DB8-817D-F92DF00215AE
nvme0n1p3 239616 585937500 EBD0A0A2-B9E5-4433-87C0-68B6B72699C7
nvme0n1p4 586178560 1329152 DE94BBA4-06D1-4D40-A16A-BFD50179D6AC
EOF
run_linux "$m" windows-free --dry-run
check "PC: Windows and free space -> beside it" "$m/out" \
  "Rot 0.1.0 for this PC" "UEFI, Secure Boot off" "Ubuntu 26.04 LTS" \
  "into 211.3 GB of free space on nvme0n1 · default" "Nothing that is there now is moved or resized." \
  "Windows 300.0 GB ntfs" "rot-0.1.0-pc-x86_64-linux.iso" "!USB stick" "!Stopped"

# 2. One ext4 file system fills the disk (the running system): USB stick.
m=$tmp/pc-full-ext4
linux_machine "$m"
{
  lsblk_disk sda 256060514304 0 sata 0 "WDC WDS256G1X0C" 21284A80
  lsblk_part sda1 sda 536870912 $ESP vfat "" "" /boot/efi
  lsblk_part sda2 sda 255522586624 $LNX ext4 "" "" /
  lsblk_disk sdb 32010928128 1 usb 1 "SanDisk Ultra" 4C530001
  lsblk_part sdb1 sdb 32009879552 $BDP vfat STICK "" /media/user/STICK
} >"$m/fx/lsblk"
sfdisk_dump sda 500118158 >"$m/fx/sfdisk.sda" <<EOF
sda1 2048 1048576 C12A7328-F81F-11D2-BA4B-00A0C93EC93B
sda2 1050624 499067535 0FC63DAF-8483-4772-8E79-3D69D8477DE4
EOF
echo /dev/sda2 >"$m/fx/mounted"
run_linux "$m" full-ext4 --dry-run
check "PC: full ext4 disk -> USB stick" "$m/out" \
  "with a USB installer · default" "No internal disk has 22.5 GB free, and nothing can be shrunk safely." \
  "sdb      32.0 GB  SanDisk Ultra (mounted; it is unmounted first)" \
  "Untouched  sda2 (ext4): it is in use by the running system" "!Rot goes"

# 3. BitLocker and a hibernated NTFS: never shrunk; the only USB disk is the
#    running live system, so no stick is offered.
m=$tmp/pc-bitlocker-hibernated
linux_machine "$m"
{
  lsblk_disk nvme0n1 1024209543168 0 nvme 0 "WD_BLACK SN850X 1000GB" 2234AB
  lsblk_part nvme0n1p1 nvme0n1 272629760 $ESP vfat "" "" ""
  lsblk_part nvme0n1p2 nvme0n1 16777216 $MSR "" "" "" ""
  lsblk_part nvme0n1p3 nvme0n1 900000000000 $BDP BitLocker "" "" ""
  lsblk_part nvme0n1p4 nvme0n1 123000000000 $BDP ntfs Data "" ""
  lsblk_disk sdb 15931539456 1 usb 1 "Kingston DataTraveler" 0019E0
  lsblk_part sdb1 sdb 15930490880 $LNX iso9660 "" "" /run/initramfs/live
} >"$m/fx/lsblk"
sfdisk_dump nvme0n1 2000409230 >"$m/fx/sfdisk.nvme0n1" <<EOF
nvme0n1p1 2048 532480 C12A7328-F81F-11D2-BA4B-00A0C93EC93B
nvme0n1p2 534528 32768 E3C9E316-0B5C-4DB8-817D-F92DF00215AE
nvme0n1p3 567296 1757812500 EBD0A0A2-B9E5-4433-87C0-68B6B72699C7
nvme0n1p4 1758380032 240234375 EBD0A0A2-B9E5-4433-87C0-68B6B72699C7
EOF
cat >"$m/fx/ntfsresize.nvme0n1p4" <<'EOF'
ntfsresize v2022.10.3 (libntfs-3g)
Failed to mount '/dev/nvme0n1p4': Operation not permitted
The NTFS partition is hibernated. Windows must be resumed and turned off
properly, so resizing could be done safely.
EOF
echo 1 >"$m/fx/ntfsresize.nvme0n1p4.status"
run_linux "$m" bitlocker --dry-run
check "PC: BitLocker and hibernated NTFS -> never shrunk" "$m/out" \
  "with a USB installer · default" \
  "nvme0n1p3 (BitLocker): Rot never resizes BitLocker" \
  "nvme0n1p4 (ntfs): Windows is hibernated or uses Fast Startup" \
  "none plugged in" "!sdb  "

# 3b. The same NTFS after a full shutdown: it can give room.
cat >"$m/fx/ntfsresize.nvme0n1p4" <<'EOF'
ntfsresize v2022.10.3 (libntfs-3g)
Device name        : /dev/nvme0n1p4
NTFS volume version: 3.1
Cluster size       : 4096 bytes
Current volume size: 122999992832 bytes (123000 MB)
Current device size: 123000000000 bytes (123000 MB)
Checking filesystem consistency ...
Accounting clusters ...
Space in use       : 40125 MB (32.6%)
Collecting resizing constraints ...
You might resize at 40124379136 bytes or 40125 MB (freeing 82875 MB).
Please make a test run using both the -n and -s options before real resizing!
EOF
echo 0 >"$m/fx/ntfsresize.nvme0n1p4.status"
run_linux "$m" ntfs-shrink --dry-run
check "PC: cleanly shut down NTFS -> shrink it" "$m/out" \
  "into up to 62.3 GB taken from Data 123.0 GB ntfs · default" \
  "nvme0n1p4 keeps at least 61.6 GB" "!USB installer"

# 3c. A second Linux on ext4, not mounted: shrink it when clean, refuse when
#     it needs a check.
m=$tmp/pc-ext4-other
linux_machine "$m"
{
  lsblk_disk sda 256060514304 0 sata 0 "Crucial MX500" 2001E2
  lsblk_part sda1 sda 536870912 $ESP vfat "" "" ""
  lsblk_part sda2 sda 255522586624 $LNX ext4 fedora "" ""
} >"$m/fx/lsblk"
cp "$tmp/pc-full-ext4/fx/sfdisk.sda" "$m/fx/"
printf 'Filesystem volume name:   fedora\nFilesystem state:         clean\nFilesystem features:      has_journal ext_attr resize_inode dir_index filetype extent 64bit flex_bg sparse_super large_file huge_file dir_nlink extra_isize metadata_csum\nBlock count:              62383443\nBlock size:               4096\n' >"$m/fx/dumpe2fs.sda2"
echo 'Estimated minimum size of the filesystem: 9765625' >"$m/fx/resize2fs.sda2"
run_linux "$m" ext4-other --dry-run
check "PC: clean unmounted ext4 -> shrink it" "$m/out" \
  "into up to 194.0 GB taken from fedora 255.5 GB ext4 · default" "!USB installer"
sed -i 's/clean$/not clean/' "$m/fx/dumpe2fs.sda2"
run_linux "$m" ext4-dirty --dry-run
check "PC: ext4 that needs a check -> left alone" "$m/out" \
  "Untouched  sda2 (ext4): it is not clean (not clean); check it with fsck first" "with a USB installer"

# 4. Legacy BIOS boot: USB stick, never in place.
m=$tmp/pc-bios
linux_machine "$m"
rm -rf "$m/root/sys/firmware/efi"
cp "$tmp/pc-windows-free/fx/lsblk" "$m/fx/lsblk"
cp "$tmp/pc-windows-free/fx/sfdisk.nvme0n1" "$m/fx/"
run_linux "$m" bios --dry-run
check "PC: legacy BIOS -> USB stick" "$m/out" "legacy BIOS" "Rot needs UEFI" "!Rot goes"

# 5. USB route end to end: the stick is a file; dd, head, umount and
#    blockdev are stand-ins that only touch that file.
m=$tmp/pc-usb-write
linux_machine "$m"
cp "$tmp/pc-full-ext4/fx/"* "$m/fx/"
sed -i 's/NAME="sdb1"/NAME="fakestick1"/; s/"sdb"/"fakestick"/g' "$m/fx/lsblk"
dev=$m/stick.img
: >"$dev"
mkdir -p "$m/web"
cp "$tmp/image.iso" "$m/web/rot-0.1.0-pc-x86_64-linux.iso"
shim "$m/bin" curl "out=''; for a; do case \$p in --output) out=\$a ;; esac; p=\$a; done; echo \"curl \$a\" >>'$m/log'; cat '$m/web/'\"\${a##*/}\" >\"\$out\""
shim "$m/bin" dd "[ \"\$1\" != --version ] || { echo 'dd (GNU coreutils) 9.5'; exit 0; }; i=''; for a; do case \$a in if=*) i=\${a#if=} ;; of=/dev/fakestick) ;; of=*) echo 'dd: wrong target' >&2; exit 9 ;; esac; done; cat \"\$i\" >'$dev'"
shim "$m/bin" head "if [ \"\$3\" = /dev/fakestick ]; then exec /usr/bin/head -c \"\$2\" '$dev'; fi; exec /usr/bin/head \"\$@\""
shim "$m/bin" umount "echo \"umount \$*\" >>'$m/log'"
shim "$m/bin" blockdev "echo \"blockdev \$*\" >>'$m/log'"
shim "$m/bin" sync ':'
shim "$m/bin" eject "echo \"eject \$*\" >>'$m/log'"
printf 'fakestick\n' | NO_COLOR=1 PATH="$m/bin:$tmp/guard:$PATH" ROT_TEST_ROOT="$m/root" HOME="$m/home" \
  script -qec "sh '$tmp/install'" /dev/null >"$m/out" 2>&1 || true
cat "$m/log" >>"$m/out" 2>/dev/null || true
check "PC: USB stick written, read back and ejected" "$m/out" \
  "curl https://assets.rot.test/rot-0.1.0-pc-x86_64-linux.iso" \
  "matches its SHA-256" "Writing Rot to /dev/fakestick" "The USB installer is written and checked." \
  "umount /media/user/STICK" "eject /dev/fakestick" "!Stopped"
if cmp -s "$dev" "$tmp/image.iso"; then
  echo "ok   PC: the stick holds the image"
else
  echo "FAIL PC: the stick does not hold the image"
  fails=$((fails + 1))
fi

# 6. A corrupted download is deleted and nothing is written.
m=$tmp/pc-bad-download
linux_machine "$m"
cp "$tmp/pc-usb-write/fx/"* "$m/fx/"
mkdir -p "$m/web"
head -c "$iso_bytes" /dev/zero >"$m/web/rot-0.1.0-pc-x86_64-linux.iso"
cp "$tmp/pc-usb-write/bin/curl" "$m/bin/curl"
sed -i "s|$tmp/pc-usb-write/web|$m/web|" "$m/bin/curl"
shim "$m/bin" dd "echo 'dd ran' >>'$m/log'; exit 9"
shim "$m/bin" sh "echo 'sh ran' >>'$m/log'; exit 9"
printf 'fakestick\n' | NO_COLOR=1 PATH="$m/bin:$tmp/guard:$PATH" ROT_TEST_ROOT="$m/root" HOME="$m/home" \
  script -qec "/bin/sh '$tmp/install'" /dev/null >"$m/out" 2>&1 || true
cat "$m/log" >>"$m/out" 2>/dev/null || true
check "PC: altered download refused" "$m/out" \
  "does not match the SHA-256 published with this release" "Nothing on this computer was changed." "!dd ran" "!sh ran"
gone "PC: the altered file was deleted" "$m/home/.cache/rot-install-0.1.0/rot-0.1.0-pc-x86_64-linux.iso.part" \
  "$m/home/.cache/rot-install-0.1.0/rot-0.1.0-pc-x86_64-linux.iso"

# ------------------------------------------------------------------- macOS

mac_machine() { # dir arm64 translated
  local m=$1 b=$1/bin
  mkdir -p "$m/fx"
  shim "$b" uname 'case $1 in -s) echo Darwin ;; -m) echo arm64 ;; *) echo Darwin ;; esac'
  shim "$b" sysctl "case \$2 in hw.optional.arm64) [ '$2' = 1 ] && echo 1 || exit 1 ;; sysctl.proc_translated) echo '$3' ;; machdep.cpu.brand_string) echo 'Apple M1' ;; esac"
  shim "$b" sw_vers 'echo 14.6.1'
  shim "$b" id 'case $1 in -Gn) echo "staff everyone admin" ;; -u) echo 501 ;; *) /usr/bin/id "$@" ;; esac'
  shim "$b" system_profiler 'printf "Hardware:\n\n    Hardware Overview:\n\n      Model Name: MacBook Pro\n      Model Identifier: MacBookPro17,1\n"'
  shim "$b" pmset "printf \"Now drawing from 'AC Power'\n -InternalBattery-0 (id=1234)\t87%%; charged; 0:00 remaining present: true\n\""
  # Partitions are folders in $m/fs; a read-only mount copies one in.
  shim "$b" diskutil "case \"\$1 \$2\" in
  'list internal') cat '$m/fx/list' ;;
  'apfs list') cat '$m/fx/apfs' ;;
  'info /') cat '$m/fx/info' ;;
  'apfs listVolumeGroups') cat '$m/fx/vg.'\$3 ;;
  'mount readOnly') [ -d '$m/fs/'\$5 ] && cp -R '$m/fs/'\$5/. \"\$4\" ;;
  'unmount '*) rm -rf \"\$2\" && mkdir \"\$2\" ;;
  'info '*) cat '$m/fx/info.'\$2 2>/dev/null ;;
  *) echo \"diskutil \$*\" >>'$m/log' ;;
esac"
  # plutil -extract KEY FORMAT -o OUT FILE|-, for the JSON these fixtures use.
  shim "$b" plutil "exec python3 -I -c '
import json, sys
a = sys.argv[1:]
key = a[a.index(\"-extract\") + 1]
try:
    d = json.load(sys.stdin if a[-1] == \"-\" else open(a[-1]))
    for k in key.split(\".\"):
        d = d[int(k)] if isinstance(d, list) else d[k]
except (LookupError, ValueError, OSError):
    sys.exit(1)
print(d if isinstance(d, str) else json.dumps(d))
' \"\$@\""
  shim "$b" sudo 'exec "$@"'
  shim "$b" caffeinate '[ "$1" != -dis ] || shift; exec "$@"'
  shim "$b" tar 'exit 0'
  shim "$b" curl "echo 'curl must not run in this test' >&2; exit 99"
}

run_mac() {
  local m=$1
  shift
  NO_COLOR=1 PATH="$m/bin:$tmp/guard:$PATH" HOME="$m/home" TMPDIR="$m/tmp" sh "$tmp/install" "$@" >"$m/out" 2>&1 || true
}

apfs_container() { # ref store ceiling free then "role|name" lines
  local ref=$1 store=$2 ceil=$3 free=$4
  shift 4
  printf '+-- Container %s 3D2B7C8E-0000-0000-0000-000000000000\n|   ====================================================\n' "$ref"
  printf '|   APFS Container Reference:     %s\n|   Size (Capacity Ceiling):      %s B (%s)\n' "$ref" "$ceil" x
  printf '|   Capacity In Use By Volumes:   %s B (x) (x%% used)\n|   Capacity Not Allocated:       %s B (x) (x%% free)\n|   |\n' $((ceil - free)) "$free"
  printf '|   +-< Physical Store %s 0000\n|   |   -----------------------------------------------------------\n|   |   APFS Physical Store Disk:   %s\n|   |   Size:                       %s B (x)\n|   |\n' "$store" "$store" "$ceil"
  local i=1 v
  for v in "$@"; do
    printf '|   +-> Volume %ss%s 0000\n|   |   ---------------------------------------------------\n' "$ref" "$i"
    printf '|   |   APFS Volume Disk (Role):   %ss%s (%s)\n|   |   Name:                      %s (Case-insensitive)\n' "$ref" "$i" "${v%%|*}" "${v#*|}"
    printf '|   |   Mount Point:               Not Mounted\n|   |   Capacity Consumed:         1000 B (1.0 KB)\n|   |\n'
    i=$((i + 1))
  done
  printf '|\n'
}

# 7. macOS with an existing Fedora Asahi Remix install and no free space.
m=$tmp/mac-fedora
mac_machine "$m" 1 0
cat >"$m/fx/list" <<'EOF'
/dev/disk0 (internal, physical):
   #:                       TYPE NAME                    SIZE       IDENTIFIER
   0:      GUID_partition_scheme                        *500.3 GB   disk0
   1:             Apple_APFS_ISC Container disk1         524.3 MB   disk0s1
   2:                 Apple_APFS Container disk3         350.0 GB   disk0s2
   3:                 Apple_APFS Container disk4         2.5 GB     disk0s3
   4:                        EFI EFI - FEDOR             524.3 MB   disk0s4
   5:           Linux Filesystem                         1.1 GB     disk0s5
   6:           Linux Filesystem                         140.4 GB   disk0s6
   7:        Apple_APFS_Recovery Container disk2         5.4 GB     disk0s7

EOF
{
  echo 'APFS Containers (4 found)'
  echo '|'
  apfs_container disk1 disk0s1 524288000 500000000 'xART|xART' 'Hardware|Hardware'
  apfs_container disk3 disk0s2 350000000000 200000000000 'System|Macintosh HD' 'Data|Macintosh HD - Data' 'Preboot|Preboot'
  apfs_container disk4 disk0s3 2500000000 900000000 'System|Fedora Linux with KDE Plasma' 'Data|Fedora Linux with KDE Plasma - Data'
  apfs_container disk2 disk0s7 5368664064 3000000000 'Recovery|Recovery'
} >"$m/fx/apfs"
printf '   Device Identifier:         disk3s1s1\n   Part of Whole:             disk3\n   APFS Physical Store:       disk0s2\n' >"$m/fx/info"
run_mac "$m" --dry-run
check "Mac: beside macOS, Fedora Asahi left untouched" "$m/out" \
  "Rot 0.1.0 for this Mac" "MacBook Pro, Apple M1, macOS 14.6.1" "disk0, 500.3 GB" \
  "\"Macintosh HD\", 350.0 GB, 200.0 GB free" \
  "Fedora Linux with KDE Plasma (Linux, 3 partitions), left untouched" \
  "Rot gets   136.0 GB, macOS keeps 214.0 GB · default" \
  "New size                  214GB, then y" "OS                        1" "!Asahi first" "!Stopped"

# 8. macOS with free space left by an earlier resize.
m=$tmp/mac-free
mac_machine "$m" 1 0
sed -e 's/^   3:.*/                    (free space)                         145.1 GB   -/' -e '/disk0s[456]$/d' \
  "$tmp/mac-fedora/fx/list" >"$m/fx/list"
{
  echo 'APFS Containers (3 found)'
  echo '|'
  apfs_container disk1 disk0s1 524288000 500000000 'xART|xART'
  apfs_container disk3 disk0s2 350000000000 200000000000 'System|Macintosh HD' 'Data|Macintosh HD - Data'
  apfs_container disk2 disk0s7 5368664064 3000000000 'Recovery|Recovery'
} >"$m/fx/apfs"
cp "$tmp/mac-fedora/fx/info" "$m/fx/info"
run_mac "$m" --dry-run
check "Mac: free space is used, macOS not resized" "$m/out" \
  "Rot gets   145.1 GB of free space; macOS is not resized · default" "!New size" "!left untouched"

# 9. Intel Mac and a Rosetta shell are refused.
m=$tmp/mac-intel
mac_machine "$m" 0 0
run_mac "$m" --dry-run
check "Mac: Intel refused" "$m/out" "This Mac has an Intel processor" "Nothing on this computer was changed."
m=$tmp/mac-rosetta
mac_machine "$m" 1 1
run_mac "$m" --dry-run
check "Mac: Rosetta shell refused" "$m/out" "This Terminal runs in Intel mode (Rosetta)"

m=$tmp/mac-maintain
mac_machine "$m" 1 0
run_mac "$m" --maintain --dry-run
check "Mac: maintenance tools" "$m/out" "v   rebuild the firmware package after a macOS update" "!Rot gets"

# 10. Changing how much macOS keeps, then quitting, under bash as macOS's
#     /bin/sh runs it.
m=$tmp/mac-fedora
printf '120GB\n250GB\nq\n' | NO_COLOR=1 PATH="$m/bin:$tmp/guard:$PATH" HOME="$m/home" TMPDIR="$m/tmp" \
  script -qec "bash --posix '$tmp/install'" /dev/null >"$m/out" 2>&1 || true
check "Mac: macOS size changed, then quit (bash --posix)" "$m/out" \
  "Choose a size from 194.0 GB (macOS keeps 40.0 GB free) to 320.0 GB (Rot gets 30.0 GB)." \
  "Rot gets   100.0 GB, macOS keeps 250.0 GB · your choice" "New size                  250GB, then y" \
  "Quit. Nothing was changed." "!Stopped"

# ------------------------------------------------------- Removing Rot (PC)

ROTBOOT=bc13c2ff-59e6-4262-a352-b275fd6f7172
ROOT86=4f68bce3-e8cd-4db1-96e7-fbcaf984b709
ESPUUID=6f1b0a3e-5d2c-4b8e-9a71-0c3d2e4f5a61
XBUUID=1c2d3e4f-5a6b-4c7d-8e9f-a0b1c2d3e4f5
RTUUID=9a8b7c6d-5e4f-4a3b-2c1d-0e9f8a7b6c5d
WINUUID=3e1f6a2b-7c4d-4e5f-8a9b-0c1d2e3f4a5b

# linux_uninstall_machine DIR: stand-ins for what removing Rot uses. FAT
# partitions are folders in DIR/fs: mounting copies one in, unmounting
# copies it back. Every change is logged to DIR/log.
linux_uninstall_machine() {
  local m=$1 b=$1/bin
  linux_machine "$m"
  mkdir -p "$m/fs" "$m/tmp"
  : >"$m/log"
  shim "$b" mount "case \" \$* \" in *remount*) echo \"mount \$*\" >>'$m/log'; exit 0 ;; esac
prev=; for a; do dev=\$prev; prev=\$a; done
[ -d '$m/fs/'\${dev##*/} ] || exit 32
cp -R '$m/fs/'\${dev##*/}/. \"\$prev\" && echo \"\$prev \${dev##*/}\" >>'$m/mnt'"
  shim "$b" umount "n=\$(awk -v d=\"\$1\" '\$1 == d { print \$2 }' '$m/mnt' | tail -n 1)
[ -n \"\$n\" ] || exit 1
rm -rf '$m/fs/'\$n && cp -R \"\$1\" '$m/fs/'\$n && find \"\$1\" -mindepth 1 -delete"
  shim "$b" efibootmgr "if [ \"\$1\" = -v ]; then cat '$m/fx/efibootmgr'; else echo \"efibootmgr \$*\" >>'$m/log'; fi"
  for c in wipefs partx e2fsck sync; do shim "$b" "$c" "echo \"$c \$*\" >>'$m/log'"; done
  shim "$b" blockdev "cat '$m/fx/size.'\${2##*/}"
}

run_uninstall() { # dir answers [args]
  local m=$1 answers=$2
  shift 2
  printf '%b' "$answers" | NO_COLOR=1 PATH="$m/bin:$tmp/guard:$PATH" ROT_TEST_ROOT="$m/root" HOME="$m/home" TMPDIR="$m/tmp" \
    timeout 60 script -qec "sh '$tmp/install' --uninstall $*" /dev/null >"$m/out" 2>&1 || true
  cat "$m/log" >>"$m/out"
}

# 11. Windows + Rot, from a live USB. Rot's space was taken from Windows,
#     its root is encrypted; the ESP is not mounted.
windows_rot() {
  local m=$1 e=$1/fs/nvme0n1p1
  linux_uninstall_machine "$m"
  {
    lsblk_disk nvme0n1 512110190592 0 nvme 0 "Samsung SSD 980 PRO 512GB" S5GXNX0R1
    lsblk_part nvme0n1p1 nvme0n1 272629760 $ESP vfat SYSTEM "EFI system partition" "" $ESPUUID
    lsblk_part nvme0n1p2 nvme0n1 16777216 $MSR "" "" "Microsoft reserved partition" ""
    lsblk_part nvme0n1p3 nvme0n1 204800000000 $BDP ntfs Windows "Basic data partition" "" $WINUUID
    lsblk_part nvme0n1p4 nvme0n1 1073741824 $ROTBOOT vfat ROTBOOT rot-boot "" $XBUUID
    lsblk_part nvme0n1p5 nvme0n1 256000000000 $ROOT86 crypto_LUKS "" rot "" $RTUUID
    lsblk_part nvme0n1p6 nvme0n1 680525824 $WRE ntfs "" "" ""
    lsblk_disk sda 32010928128 1 usb 1 "SanDisk Ultra" 4C530001
    printf 'NAME="sda1" PKNAME="sda" TYPE="part" SIZE="5000000000" RM="1" RO="0" TRAN="" HOTPLUG="1" MODEL="" SERIAL="" PTTYPE="dos" PARTTYPE="0x0" FSTYPE="iso9660" LABEL="Ubuntu 26.04 LTS amd64" PARTLABEL="" MOUNTPOINT="/cdrom"\n'
  } >"$m/fx/lsblk"
  sfdisk_dump nvme0n1 1000215182 >"$m/fx/sfdisk.nvme0n1" <<EOF
nvme0n1p1 2048 532480 C12A7328-F81F-11D2-BA4B-00A0C93EC93B
nvme0n1p2 534528 32768 E3C9E316-0B5C-4DB8-817D-F92DF00215AE
nvme0n1p3 567296 400000000 EBD0A0A2-B9E5-4433-87C0-68B6B72699C7
nvme0n1p4 400567296 2097152 BC13C2FF-59E6-4262-A352-B275FD6F7172
nvme0n1p5 402664448 500000000 4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709
nvme0n1p6 902664448 1329152 DE94BBA4-06D1-4D40-A16A-BFD50179D6AC
EOF
  cp "$tmp/pc-bitlocker-hibernated/fx/ntfsresize.nvme0n1p4" "$m/fx/ntfsresize.nvme0n1p3"
  echo $(((902664447 + 1 - 567296) * 512)) >"$m/fx/size.nvme0n1p3"
  mkdir -p "$e/EFI/Microsoft/Boot" "$e/EFI/BOOT" "$e/EFI/systemd" "$e/loader/entries"
  echo windows-boot-manager >"$e/EFI/Microsoft/Boot/bootmgfw.efi"
  echo systemd-boot >"$e/EFI/systemd/systemd-bootx64.efi"
  echo systemd-boot >"$e/EFI/BOOT/BOOTX64.EFI"
  printf 'timeout 5\npreferred nixos-0a1b2c.conf\ndefault nixos-*\neditor 0\nconsole-mode keep\n' >"$e/loader/loader.conf"
  echo seed >"$e/loader/random-seed"
  mkdir -p "$m/fs/nvme0n1p4/loader/entries" "$m/fs/nvme0n1p4/EFI/nixos"
  printf 'title Rot\nversion Generation 1 NixOS Yarara 26.11, built on 2026-12-01\nlinux /EFI/nixos/k.efi\nsort-key nixos\n' \
    >"$m/fs/nvme0n1p4/loader/entries/nixos-0a1b2c.conf"
  cat >"$m/fx/efibootmgr" <<EOF
BootCurrent: 0001
Timeout: 0 seconds
BootOrder: 0003,0002,0000,0001
Boot0000* Windows Boot Manager	HD(1,GPT,$ESPUUID,0x800,0x82000)/File(\\EFI\\Microsoft\\Boot\\bootmgfw.efi)WINDOWS.........x...B.C.D.O.B.J.E.C.T.=.{.9.d.e.a.8.6.2.c.}...
Boot0001* UEFI: SanDisk Ultra	PciRoot(0x0)/Pci(0x14,0x0)/USB(1,0)/HD(1,MBR,0x0,0x800,0x1000)..BO
Boot0002* UEFI: PXE IPv4 Intel(R) Ethernet Connection	PciRoot(0x0)/Pci(0x1f,0x6)/MAC(001122334455,0)/IPv4(0.0.0.0,0,DHCP)..BO
Boot0003* Linux Boot Manager	HD(1,GPT,$ESPUUID,0x800,0x82000)/File(\\EFI\\systemd\\systemd-bootx64.efi)
EOF
}
m=$tmp/un-windows
e=$m/fs/nvme0n1p1
windows_rot "$m"
run_uninstall "$m" '' --dry-run
check "Uninstall PC: Windows + Rot, the plan" "$m/out" \
  "Remove Rot from this PC" "nvme0n1p4 boot 1.1 GB, nvme0n1p5 root 256.0 GB, encrypted · detected" \
  "remove EFI/systemd/systemd-bootx64.efi" "EFI/BOOT/BOOTX64.EFI becomes EFI/Microsoft/Boot/bootmgfw.efi again" \
  "remove loader/loader.conf" "Kept       Windows" "delete \"Linux Boot Manager\" (Boot0003), which starts Rot" \
  "\"Windows Boot Manager\" (Boot0000)" "It moves to the front" \
  "Space      257.1 GB becomes unused space · default" "nvme0n1p3, Windows 204.8 GB ntfs, comes right before it. If Rot was installed by shrinking it," \
  "type g at the question" "!efibootmgr -q" "!Stopped"
run_uninstall "$m" 'g\nyes\n'
check "Uninstall PC: Windows + Rot, removed and Windows grown" "$m/out" \
  "Type yes to remove Rot, g to also give its space to nvme0n1p3, or q to quit:" \
  "Space      257.1 GB goes to nvme0n1p3, Windows 204.8 GB ntfs · your choice" \
  "Type yes to remove Rot and grow nvme0n1p3, k to leave the space unused instead" \
  "efibootmgr -q -b 0003 -B" "efibootmgr -q -o 0000,0002,0001" \
  "wipefs -q -a /dev/nvme0n1p5 /dev/nvme0n1p4" "sfdisk -q --no-reread --delete /dev/nvme0n1 4 5" \
  "sfdisk -q --no-reread --wipe-partitions never -N 3 /dev/nvme0n1" ",902097152" \
  "ntfsresize --no-progress-bar /dev/nvme0n1p3 <y" "Rot is removed." "nvme0n1p3 has its space back." \
  "it starts \"Windows Boot Manager\"" "!Stopped" "!efibootmgr -q -c"
file_is "Uninstall PC: Windows Boot Manager is the fallback loader again" "$e/EFI/BOOT/BOOTX64.EFI" windows-boot-manager
file_is "Uninstall PC: Windows' own files are untouched" "$e/EFI/Microsoft/Boot/bootmgfw.efi" windows-boot-manager
gone "Uninstall PC: Rot's systemd-boot and loader files are gone" "$e/EFI/systemd" "$e/loader"

# 11b. The same, answered with yes alone: Windows is not resized.
m=$tmp/un-windows-keep
windows_rot "$m"
run_uninstall "$m" 'yes\n'
check "Uninstall PC: Windows + Rot, space left unused" "$m/out" \
  "sfdisk -q --no-reread --delete /dev/nvme0n1 4 5" "Rot is removed." \
  "!-N 3" "!ntfsresize --no-progress-bar" "!has its space back" "!Stopped"

# 11c. rot-install recorded that it shrank Windows (rot/alongside.json):
#      yes alone gives Windows back its size before, and no more.
m=$tmp/un-windows-record
windows_rot "$m"
mkdir -p "$m/fs/nvme0n1p4/rot"
printf '{\n  "shrunk": {\n    "partuuid": "%s",\n    "fs": "ntfs",\n    "original_size_bytes": %s\n  },\n  "created": [\n    "%s",\n    "%s"\n  ]\n}\n' \
  "$(printf '%s' "$WINUUID" | tr '[:lower:]' '[:upper:]')" $((450000000 * 512)) "$XBUUID" "$RTUUID" >"$m/fs/nvme0n1p4/rot/alongside.json"
echo $((450000000 * 512)) >"$m/fx/size.nvme0n1p3"
run_uninstall "$m" 'yes\n'
check "Uninstall PC: recorded shrink -> Windows grows back by default" "$m/out" \
  "Space      25.6 GB goes to nvme0n1p3, Windows 204.8 GB ntfs · default" \
  "Rot's space was taken from it; it grows back to its size before." \
  "Type yes to remove Rot and grow nvme0n1p3, k to leave the space unused instead" \
  "sfdisk -q --no-reread --wipe-partitions never -N 3 /dev/nvme0n1" ",450000000" \
  "ntfsresize --no-progress-bar /dev/nvme0n1p3 <y" "nvme0n1p3 has its space back." "!Stopped"

# 11d. Recorded as installed into free space: nothing is offered to grow.
m=$tmp/un-windows-free-record
windows_rot "$m"
mkdir -p "$m/fs/nvme0n1p4/rot"
printf '{"shrunk":null,"created":["%s","%s"]}' "$XBUUID" "$RTUUID" >"$m/fs/nvme0n1p4/rot/alongside.json"
run_uninstall "$m" 'g\nyes\n'
check "Uninstall PC: recorded free space -> nothing grows" "$m/out" \
  "257.1 GB becomes unused space · detected" "The Rot installer put Rot into free space." \
  "Type yes to remove Rot, or q to quit:" "Rot is removed." "!-N 3" "!ntfsresize --no-progress-bar" "!Stopped"

# 11e. A record that does not name Rot's partitions: refused.
m=$tmp/un-windows-bad-record
windows_rot "$m"
mkdir -p "$m/fs/nvme0n1p4/rot"
printf '{"shrunk":null,"created":["%s"]}' "$XBUUID" >"$m/fs/nvme0n1p4/rot/alongside.json"
run_uninstall "$m" 'yes\n'
check "Uninstall PC: a record that does not match is refused" "$m/out" \
  "does not name partition $RTUUID" "Nothing on this computer was changed." "!wipefs" "!sfdisk -q" "!efibootmgr -q"

# 12. Fedora (GRUB) + Rot, from the running Fedora, sharing the ESP with a
#     systemd-boot that another system's entries also use. Rot went into
#     free space after Fedora's root, which is mounted.
m=$tmp/un-fedora
linux_uninstall_machine "$m"
mkdir -p "$m/root/boot/efi"
echo 'PRETTY_NAME="Fedora Linux 43 (Workstation Edition)"' >"$m/root/etc/os-release"
e=$m/root/boot/efi
{
  lsblk_disk sda 512110190592 0 sata 0 "Crucial MX500" 2001E2
  lsblk_part sda1 sda 629145600 $ESP vfat "" "EFI System Partition" "$e" $ESPUUID
  lsblk_part sda2 sda 1073741824 $LNX ext4 "" "" /boot
  lsblk_part sda3 sda 200000000000 $LNX ext4 fedora "" /
  lsblk_part sda4 sda 1073741824 $ROTBOOT vfat ROTBOOT rot-boot "" $XBUUID
  lsblk_part sda5 sda 300000000000 $ROOT86 ext4 rot rot "" $RTUUID
} >"$m/fx/lsblk"
sfdisk_dump sda 1000215182 >"$m/fx/sfdisk.sda" <<EOF
sda1 2048 1228800 C12A7328-F81F-11D2-BA4B-00A0C93EC93B
sda2 1230848 2097152 0FC63DAF-8483-4772-8E79-3D69D8477DE4
sda3 3328000 390625000 0FC63DAF-8483-4772-8E79-3D69D8477DE4
sda4 393953000 2097152 BC13C2FF-59E6-4262-A352-B275FD6F7172
sda5 396050152 585937500 4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709
EOF
echo /dev/sda3 >"$m/fx/mounted"
mkdir -p "$e/EFI/fedora" "$e/EFI/BOOT" "$e/EFI/systemd" "$e/loader/entries"
echo shim >"$e/EFI/fedora/shimx64.efi"
echo grub >"$e/EFI/fedora/grubx64.efi"
echo fallback >"$e/EFI/BOOT/fbx64.efi"
echo systemd-boot >"$e/EFI/systemd/systemd-bootx64.efi"
echo systemd-boot >"$e/EFI/BOOT/BOOTX64.EFI"
printf 'timeout 5\npreferred nixos-0a1b2c.conf\ndefault nixos-*\nconsole-mode keep\n' >"$e/loader/loader.conf"
echo seed >"$e/loader/random-seed"
printf 'title Fedora\nefi /EFI/fedora/shimx64.efi\nsort-key z-fedora\n' >"$e/loader/entries/rot-chainload-fedora.conf"
printf 'title Arch Linux\nlinux /vmlinuz-linux\n' >"$e/loader/entries/arch.conf"
mkdir -p "$m/fs/sda4/loader/entries"
printf 'title Rot (gaming)\nsort-key nixos\n' >"$m/fs/sda4/loader/entries/nixos-0a1b2c+3-0.conf"
cat >"$m/fx/efibootmgr" <<EOF
BootCurrent: 0001
BootOrder: 0004,0001
Boot0001* Fedora	HD(1,GPT,$ESPUUID,0x800,0x12c000)/\\EFI\\fedora\\shimx64.efi
Boot0004* Linux Boot Manager	HD(1,GPT,$ESPUUID,0x800,0x12c000)/\\EFI\\systemd\\systemd-bootx64.efi
EOF
run_uninstall "$m" 'maybe\nyes\n'
check "Uninstall PC: Fedora + Rot with a shared systemd-boot" "$m/out" \
  "Fedora Linux 43 (Workstation Edition)" "remove loader/entries/rot-chainload-fedora.conf" \
  "loader/loader.conf: drop the lines that choose Rot" "Kept       Fedora, systemd-boot with \"Arch Linux\"" \
  "\"Linux Boot Manager\" (Boot0004)" "sda3 before it stays as it is: it is mounted at /" \
  "Type yes to remove Rot, or q to quit:" "wipefs -q -a /dev/sda5 /dev/sda4" "sfdisk -q --no-reread --delete /dev/sda 4 5" \
  "Rot is removed." "!efibootmgr -q" "!-N 3" "!delete \"Linux Boot Manager\"" "!Stopped"
file_is "Uninstall PC: loader.conf keeps only the other settings" "$e/loader/loader.conf" "$(printf 'timeout 5\nconsole-mode keep')"
file_is "Uninstall PC: the shared systemd-boot stays" "$e/EFI/systemd/systemd-bootx64.efi" systemd-boot
gone "Uninstall PC: Rot's chainload entry is gone" "$e/loader/entries/rot-chainload-fedora.conf"
file_is "Uninstall PC: Fedora's files are untouched" "$e/EFI/fedora/shimx64.efi" shim

# 13. Something named like Rot that is not laid out as rot-install lays it
#     out (its root does not follow its boot partition): refused.
m=$tmp/un-odd
linux_uninstall_machine "$m"
grep -v 'NAME="sda[23]"' "$tmp/un-fedora/fx/lsblk" >"$m/fx/lsblk"
sfdisk_dump sda 1000215182 >"$m/fx/sfdisk.sda" <<EOF
sda1 2048 1228800 C12A7328-F81F-11D2-BA4B-00A0C93EC93B
sda4 393953000 2097152 BC13C2FF-59E6-4262-A352-B275FD6F7172
sda5 400000000 566406250 4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709
EOF
run_uninstall "$m" 'yes\n'
check "Uninstall PC: a Rot-looking but unknown layout is refused" "$m/out" \
  "not the way the Rot installer lays it" "sda4: ROTBOOT" "sda5: rot 300.0 GB ext4, partition name \"rot\"" \
  "Nothing on this computer was changed." "!wipefs" "!sfdisk -q" "!efibootmgr -q"

# 14. Rot alone on the PC: nothing else would start.
m=$tmp/un-only
linux_uninstall_machine "$m"
{
  lsblk_disk nvme0n1 512110190592 0 nvme 0 "WD Blue SN580" 2311
  lsblk_part nvme0n1p1 nvme0n1 1073741824 $ESP vfat ESP ESP "" $ESPUUID
  lsblk_part nvme0n1p2 nvme0n1 511000000000 $ROOT86 ext4 rot rot "" $RTUUID
} >"$m/fx/lsblk"
sfdisk_dump nvme0n1 1000215182 >"$m/fx/sfdisk.nvme0n1" <<EOF
nvme0n1p1 2048 2097152 C12A7328-F81F-11D2-BA4B-00A0C93EC93B
nvme0n1p2 2099200 998115983 4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709
EOF
run_uninstall "$m" 'yes\n'
check "Uninstall PC: Rot alone -> nothing else to boot" "$m/out" \
  "Rot is the only system on nvme0n1" "install another system onto that disk" "!wipefs" "!sfdisk -q" "!efibootmgr -q"

# 15. From the running Rot: a pointer to the other system.
m=$tmp/un-running
linux_uninstall_machine "$m"
echo 'NAME="Rot"' >"$m/root/etc/os-release"
sed "s|\"$tmp/un-fedora/root/boot/efi\"|\"/efi\"|; s|ROTBOOT\" PARTLABEL=\"rot-boot\" MOUNTPOINT=\"\"|ROTBOOT\" PARTLABEL=\"rot-boot\" MOUNTPOINT=\"/boot\"|" \
  "$tmp/un-fedora/fx/lsblk" >"$m/fx/lsblk"
cp "$tmp/un-fedora/fx/sfdisk.sda" "$m/fx/"
run_uninstall "$m" 'yes\n'
check "Uninstall PC: from inside Rot -> use the other system" "$m/out" \
  "Rot cannot remove itself while it runs" "!wipefs" "!sfdisk -q"

# ------------------------------------------------------ Removing Rot (Mac)

ROT_VG=0B5E6F70-1A2B-4C3D-8E9F-A1B2C3D4E5F6

# rot_mac DIR: macOS, then Rot (stub disk0s3, EFI disk0s4, Linux disk0s5),
# then what $2 adds before macOS recovery.
rot_mac() {
  local m=$1
  mac_machine "$m" 1 0
  mkdir -p "$m/tmp" "$m/fs/disk0s4/asahi" "$m/fs/disk0s4/loader/entries"
  : >"$m/log"
  printf '{"vgid": "%s", "system_version": {}}' "$(printf '%s' "$ROT_VG" | tr '[:upper:]' '[:lower:]')" >"$m/fs/disk0s4/asahi/stub_info.json"
  printf 'title Rot\nsort-key nixos\n' >"$m/fs/disk0s4/loader/entries/nixos-0a1b2c.conf"
  printf '{"Containers": [{"VolumeGroups": [{"APFSVolumeGroupUUID": "%s"}]}]}' "$ROT_VG" >"$m/fx/vg.disk5"
  printf '{"Containers": [{"VolumeGroups": [{"APFSVolumeGroupUUID": "C0FFEE00-0000-4000-8000-000000000001"}]}]}' >"$m/fx/vg.disk4"
  local i
  for i in 3 4 5 6 7 8 9; do
    printf '   Device Identifier:         disk0s%s\n   Disk / Partition UUID:     00000000-0000-4000-8000-00000000000%s\n   Mounted:                   No\n' "$i" "$i" \
      >"$m/fx/info.disk0s$i"
  done
  printf '   Device Identifier:         disk3s1s1\n   Part of Whole:             disk3\n   APFS Physical Store:       disk0s2\n' >"$m/fx/info"
}

run_mac_uninstall() { # dir answers [args]
  local m=$1 answers=$2
  shift 2
  printf '%b' "$answers" | NO_COLOR=1 PATH="$m/bin:$tmp/guard:$PATH" HOME="$m/home" TMPDIR="$m/tmp" \
    timeout 60 script -qec "bash --posix '$tmp/install' --uninstall $*" /dev/null >"$m/out" 2>&1 || true
  cat "$m/log" >>"$m/out"
}

# 16. Rot right after macOS, then Fedora Asahi Remix: only Rot goes, and
#     macOS grows into its space.
m=$tmp/un-mac-fedora
rot_mac "$m"
cat >"$m/fx/list" <<'EOF'
/dev/disk0 (internal, physical):
   #:                       TYPE NAME                    SIZE       IDENTIFIER
   0:      GUID_partition_scheme                        *500.3 GB   disk0
   1:             Apple_APFS_ISC Container disk1         524.3 MB   disk0s1
   2:                 Apple_APFS Container disk3         250.0 GB   disk0s2
   3:                 Apple_APFS Container disk5         2.5 GB     disk0s3
   4:                        EFI EFI - ROT               1.1 GB     disk0s4
   5:           Linux Filesystem                         100.0 GB   disk0s5
   6:                 Apple_APFS Container disk4         2.5 GB     disk0s6
   7:                        EFI EFI - FEDOR             524.3 MB   disk0s7
   8:           Linux Filesystem                         1.1 GB     disk0s8
   9:           Linux Filesystem                         137.4 GB   disk0s9
  10:        Apple_APFS_Recovery Container disk2         5.4 GB     disk0s10

EOF
{
  echo 'APFS Containers (5 found)'
  echo '|'
  apfs_container disk1 disk0s1 524288000 500000000 'xART|xART' 'Hardware|Hardware'
  apfs_container disk3 disk0s2 250000000000 100000000000 'System|Macintosh HD' 'Data|Macintosh HD - Data' 'Preboot|Preboot'
  apfs_container disk5 disk0s3 2500000000 900000000 'System|Rot' 'Data|Rot - Data' 'Preboot|Preboot' 'Recovery|Recovery'
  apfs_container disk4 disk0s6 2500000000 900000000 'System|Fedora Linux with KDE Plasma' 'Data|Fedora Linux with KDE Plasma - Data'
  apfs_container disk2 disk0s10 5368664064 3000000000 'Recovery|Recovery'
} >"$m/fx/apfs"
run_mac_uninstall "$m" '' --dry-run
check "Uninstall Mac: Rot + Fedora Asahi, the plan" "$m/out" \
  "Remove Rot from this Mac" "\"Macintosh HD\" (disk0s2), 250.0 GB, left untouched" \
  "\"Rot\": boot stub disk0s3, EFI disk0s4, Linux disk0s5, 103.6 GB · detected" \
  "\"Fedora Linux with KDE Plasma\" (another system, disk0s6), left untouched" \
  "macOS grows by 103.6 GB into the freed space · default" "!diskutil apfs" "!Stopped"
run_mac_uninstall "$m" 'yes\n'
check "Uninstall Mac: only Rot is removed, macOS grows" "$m/out" \
  "diskutil apfs deleteContainer disk0s3" "diskutil eraseVolume free free disk0s4" \
  "diskutil eraseVolume free free disk0s5" "diskutil apfs resizeContainer disk0s2 0" \
  "macOS has the space back." "System Settings > General > Startup Disk" "!Stopped"
check "Uninstall Mac: Fedora and macOS recovery are left alone" "$m/log" \
  "!disk0s6" "!disk0s7" "!disk0s8" "!disk0s9" "!disk0s1 " "!disk0s10"

# 17. Only Rot beside macOS; the freed space is kept unused (k).
m=$tmp/un-mac-only
rot_mac "$m"
sed -e '/disk0s[6789]$/d' "$tmp/un-mac-fedora/fx/list" >"$m/fx/list"
grep -v 'disk4\|Fedora' "$tmp/un-mac-fedora/fx/apfs" >"$m/fx/apfs.tmp" || true
{
  echo 'APFS Containers (4 found)'
  echo '|'
  apfs_container disk1 disk0s1 524288000 500000000 'xART|xART'
  apfs_container disk3 disk0s2 250000000000 100000000000 'System|Macintosh HD' 'Data|Macintosh HD - Data'
  apfs_container disk5 disk0s3 2500000000 900000000 'System|Rot' 'Data|Rot - Data'
  apfs_container disk2 disk0s10 5368664064 3000000000 'Recovery|Recovery'
} >"$m/fx/apfs"
run_mac_uninstall "$m" 'k\nyes\n'
check "Uninstall Mac: only Rot, space left unused on request" "$m/out" \
  "103.6 GB becomes free space · your choice" "diskutil apfs deleteContainer disk0s3" \
  "diskutil eraseVolume free free disk0s5" "Rot is removed." "!Stopped"
check "Uninstall Mac: macOS is not resized" "$m/log" "!resizeContainer"

# 18. A stub named Rot whose EFI partition names another stub: refused.
m=$tmp/un-mac-odd
rot_mac "$m"
cp "$tmp/un-mac-only/fx/list" "$tmp/un-mac-only/fx/apfs" "$m/fx/"
printf '{"vgid": "c0ffee00-0000-4000-8000-000000000002"}' >"$m/fs/disk0s4/asahi/stub_info.json"
run_mac_uninstall "$m" 'yes\n'
check "Uninstall Mac: an unrecognised Rot is refused" "$m/out" \
  "\"Rot\" (disk0s3): its EFI partition does not name its boot stub" "Apple_APFS_Recovery" \
  "Nothing on this computer was changed." "!diskutil apfs deleteContainer" "!eraseVolume"

# 19. A second macOS between macOS and Rot, and Rot's stub larger than
#     usual: the stub is still Rot's (found by what its EFI partition names,
#     never by size), the other macOS is kept, and macOS cannot grow.
m=$tmp/un-mac-second
rot_mac "$m"
cat >"$m/fx/list" <<'EOF'
/dev/disk0 (internal, physical):
   #:                       TYPE NAME                    SIZE       IDENTIFIER
   0:      GUID_partition_scheme                        *1.0 TB     disk0
   1:             Apple_APFS_ISC Container disk1         524.3 MB   disk0s1
   2:                 Apple_APFS Container disk3         500.0 GB   disk0s2
   3:                 Apple_APFS Container disk6         300.0 GB   disk0s6
   4:                 Apple_APFS Container disk5         8.0 GB     disk0s3
   5:                        EFI EFI - ROT               1.1 GB     disk0s4
   6:           Linux Filesystem                         180.0 GB   disk0s5
   7:        Apple_APFS_Recovery Container disk2         5.4 GB     disk0s10

EOF
{
  echo 'APFS Containers (5 found)'
  echo '|'
  apfs_container disk1 disk0s1 524288000 500000000 'xART|xART'
  apfs_container disk3 disk0s2 500000000000 200000000000 'System|Macintosh HD' 'Data|Macintosh HD - Data'
  apfs_container disk6 disk0s6 300000000000 250000000000 'System|Sonoma' 'Data|Sonoma - Data'
  apfs_container disk5 disk0s3 8000000000 6000000000 'System|Rot' 'Data|Rot - Data'
  apfs_container disk2 disk0s10 5368664064 3000000000 'Recovery|Recovery'
} >"$m/fx/apfs"
printf '{"Containers": [{"VolumeGroups": [{"APFSVolumeGroupUUID": "C0FFEE00-0000-4000-8000-000000000006"}]}]}' >"$m/fx/vg.disk6"
run_mac_uninstall "$m" 'g\nyes\n'
check "Uninstall Mac: Rot after a second macOS, found without a size rule" "$m/out" \
  "\"Rot\": boot stub disk0s3, EFI disk0s4, Linux disk0s5, 189.1 GB · detected" \
  "macOS volume \"Sonoma\" (disk0s6), left untouched" \
  "Another system sits between it and macOS" "Type yes to remove Rot, or q to quit:" \
  "diskutil apfs deleteContainer disk0s3" "diskutil eraseVolume free free disk0s5" "Rot is removed." \
  "!Stopped"
check "Uninstall Mac: the second macOS is not touched and macOS not resized" "$m/log" "!disk0s6" "!resizeContainer"

echo
if [ "$fails" -eq 0 ]; then
  echo "All bootstrap tests passed."
else
  echo "$fails bootstrap test(s) failed."
  exit 1
fi
