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
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
src=$(dirname "$here")
tmp=$(mktemp -d)
trap '[ -n "${KEEP:-}" ] || rm -rf "$tmp"' EXIT
fails=0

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
ROT_PC_ISO_SHA256='$iso_sha'
ROT_PC_ISO_SIZE='$iso_bytes'
ROT_APPLE_ZIP='rot-0.1.0-apple-silicon-aarch64-linux.zip'
ROT_APPLE_ZIP_SHA256='$zero64'
ROT_APPLE_ZIP_SIZE='2500000000'
ROT_APPLE_DATA='installer_data.json'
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

shim() {
  mkdir -p "$1"
  printf '#!/bin/sh\n%s\n' "$3" >"$1/$2"
  chmod +x "$1/$2"
}

if command -v "${SHELLCHECK:-shellcheck}" >/dev/null 2>&1; then
  sc=${SHELLCHECK:-shellcheck}
  awk "/^LX_NS_SCRIPT='/{f=1; next} f && /^'\$/{exit} f" "$tmp/install" >"$tmp/ns.sh"
  if "$sc" -s sh "$tmp/install" && "$sc" -s dash "$tmp/install" && "$sc" -s sh "$tmp/ns.sh"; then
    echo "ok   shellcheck (sh, dash, namespace script)"
  else
    echo "FAIL shellcheck"
    fails=$((fails + 1))
  fi
else
  echo "skip shellcheck (not installed)"
fi
for shell in dash bash; do
  if command -v "$shell" >/dev/null 2>&1; then
    "$shell" -n "$tmp/install" && echo "ok   $shell -n" || {
      echo "FAIL $shell -n"
      fails=$((fails + 1))
    }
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
  shim "$b" sfdisk "d=\${2##*/}; [ -f '$m/fx/sfdisk.'\$d ] && cat '$m/fx/sfdisk.'\$d"
  shim "$b" findmnt "grep -qx -- \"\$4\" '$m/fx/mounted' 2>/dev/null"
  shim "$b" blkid 'exit 2'
  shim "$b" ntfsresize "for d; do :; done; d=\${d##*/}; cat '$m/fx/ntfsresize.'\$d; exit \$(cat '$m/fx/ntfsresize.'\$d.status 2>/dev/null || echo 0)"
  shim "$b" dumpe2fs "d=\${2##*/}; cat '$m/fx/dumpe2fs.'\$d"
  shim "$b" resize2fs "d=\${2##*/}; cat '$m/fx/resize2fs.'\$d"
  shim "$b" curl "echo 'curl must not run in this test' >&2; exit 99"
  : >"$m/fx/mounted"
}

lsblk_disk() { # name size rm tran hotplug model serial
  printf 'NAME="%s" PKNAME="" TYPE="disk" SIZE="%s" RM="%s" RO="0" TRAN="%s" HOTPLUG="%s" MODEL="%s" SERIAL="%s" PTTYPE="gpt" PARTTYPE="" FSTYPE="" LABEL="" PARTLABEL="" MOUNTPOINT=""\n' "$@"
}
lsblk_part() { # name parent size parttype fstype label partlabel mountpoint
  printf 'NAME="%s" PKNAME="%s" TYPE="part" SIZE="%s" RM="0" RO="0" TRAN="" HOTPLUG="0" MODEL="" SERIAL="" PTTYPE="gpt" PARTTYPE="%s" FSTYPE="%s" LABEL="%s" PARTLABEL="%s" MOUNTPOINT="%s"\n' "$@"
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
  NO_COLOR=1 PATH="$m/bin:$PATH" ROT_TEST_ROOT="$m/root" HOME="$m/home" sh "$tmp/install" "$@" >"$m/out" 2>&1 || true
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
shim "$m/bin" curl "out=''; for a; do case \$p in --output) out=\$a ;; esac; p=\$a; done; cat '$m/web/'\"\${a##*/}\" >\"\$out\""
shim "$m/bin" dd "[ \"\$1\" != --version ] || { echo 'dd (GNU coreutils) 9.5'; exit 0; }; i=''; for a; do case \$a in if=*) i=\${a#if=} ;; of=/dev/fakestick) ;; of=*) echo 'dd: wrong target' >&2; exit 9 ;; esac; done; cat \"\$i\" >'$dev'"
shim "$m/bin" head "if [ \"\$3\" = /dev/fakestick ]; then exec /usr/bin/head -c \"\$2\" '$dev'; fi; exec /usr/bin/head \"\$@\""
shim "$m/bin" umount "echo \"umount \$*\" >>'$m/log'"
shim "$m/bin" blockdev "echo \"blockdev \$*\" >>'$m/log'"
shim "$m/bin" sync ':'
shim "$m/bin" eject "echo \"eject \$*\" >>'$m/log'"
printf 'fakestick\n' | NO_COLOR=1 PATH="$m/bin:$PATH" ROT_TEST_ROOT="$m/root" HOME="$m/home" \
  script -qec "sh '$tmp/install'" /dev/null >"$m/out" 2>&1 || true
cat "$m/log" >>"$m/out" 2>/dev/null || true
check "PC: USB stick written, read back and ejected" "$m/out" \
  "matches its SHA-256" "Writing Rot to /dev/fakestick" "The USB installer is written and checked." \
  "umount /media/user/STICK" "eject /dev/fakestick" "!Stopped"
cmp -s "$dev" "$tmp/image.iso" && echo "ok   PC: the stick holds the image" || {
  echo "FAIL PC: the stick does not hold the image"
  fails=$((fails + 1))
}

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
printf 'fakestick\n' | NO_COLOR=1 PATH="$m/bin:$PATH" ROT_TEST_ROOT="$m/root" HOME="$m/home" \
  script -qec "/bin/sh '$tmp/install'" /dev/null >"$m/out" 2>&1 || true
cat "$m/log" >>"$m/out" 2>/dev/null || true
check "PC: altered download refused" "$m/out" \
  "does not match the SHA-256 published with this release" "Nothing on this computer was changed." "!dd ran" "!sh ran"
[ ! -e "$m/home/.cache/rot-install-0.1.0/rot-0.1.0-pc-x86_64-linux.iso.part" ] &&
  [ ! -e "$m/home/.cache/rot-install-0.1.0/rot-0.1.0-pc-x86_64-linux.iso" ] &&
  echo "ok   PC: the altered file was deleted" || {
  echo "FAIL PC: the altered file was kept"
  fails=$((fails + 1))
}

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
  shim "$b" diskutil "case \"\$1 \$2\" in 'list internal') cat '$m/fx/list' ;; 'apfs list') cat '$m/fx/apfs' ;; 'info /') cat '$m/fx/info' ;; esac"
  for c in plutil caffeinate tar sudo; do shim "$b" "$c" 'exit 0'; done
  shim "$b" curl "echo 'curl must not run in this test' >&2; exit 99"
}

run_mac() {
  local m=$1
  shift
  NO_COLOR=1 PATH="$m/bin:$PATH" HOME="$m/home" TMPDIR="$m/tmp" sh "$tmp/install" "$@" >"$m/out" 2>&1 || true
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
printf '120GB\n250GB\nq\n' | NO_COLOR=1 PATH="$m/bin:$PATH" HOME="$m/home" TMPDIR="$m/tmp" \
  script -qec "bash --posix '$tmp/install'" /dev/null >"$m/out" 2>&1 || true
check "Mac: macOS size changed, then quit (bash --posix)" "$m/out" \
  "Choose a size from 194.0 GB (macOS keeps 40.0 GB free) to 320.0 GB (Rot gets 30.0 GB)." \
  "Rot gets   100.0 GB, macOS keeps 250.0 GB · your choice" "New size                  250GB, then y" \
  "Quit. Nothing was changed." "!Stopped"

echo
if [ "$fails" -eq 0 ]; then
  echo "All bootstrap tests passed."
else
  echo "$fails bootstrap test(s) failed."
  exit 1
fi
