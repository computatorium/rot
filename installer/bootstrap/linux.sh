# shellcheck shell=sh
# Linux on an x86-64 UEFI PC. With room on an internal disk (free space, or
# an unmounted NTFS or ext4 partition that can shrink safely) Rot installs
# beside what is there: the PC installer image is downloaded, checked, and
# its own rot-install runs from it in a private mount namespace, so nothing
# on this system (its /nix included) is touched until rot-install's own
# confirmation. Otherwise the image is written to a USB stick.

LX_NEED=$((21 * GIB))
LX_KEEP=$((20 * GIB))
LX_ESP=c12a7328-f81f-11d2-ba4b-00a0c93ec93b
LX_HIDDEN_TYPES=' e3c9e316-0b5c-4db8-817d-f92df00215ae de94bba4-06d1-4d40-a16a-bfd50179d6ac '
LX_SYSTEM_MOUNTS=' / /boot /boot/efi /efi /usr /var /home /nix /nix/store [SWAP] /iso /cdrom /run/initramfs/live /run/archiso/bootmnt /run/live/medium /lib/live/mount/medium /run/rootfsbase '
LX_NL='
'

linux_power_source() {
  ac='' bat=''
  for d in "$ROT_ROOT"/sys/class/power_supply/*; do
    [ -r "$d/type" ] || continue
    case $(cat "$d/type") in
      Mains | USB) [ "$(cat "$d/online" 2>/dev/null)" != 1 ] || ac=1 ;;
      Battery)
        [ "$(cat "$d/scope" 2>/dev/null)" != Device ] || continue
        [ -n "$bat" ] || bat=$(cat "$d/capacity" 2>/dev/null)
        ;;
    esac
  done
  if [ -n "$ac" ]; then
    echo ac
  elif [ -n "$bat" ]; then
    echo "battery $bat"
  else
    echo none
  fi
}

as_root() {
  if [ -z "$LX_SUDO" ]; then "$@"; else "$LX_SUDO" "$@"; fi
}

lx_root() {
  LX_SUDO=
  [ "$(id -u)" != 0 ] || return 0
  for c in sudo doas; do
    if command -v "$c" >/dev/null 2>&1; then
      LX_SUDO=$c
      break
    fi
  done
  [ -n "$LX_SUDO" ] || die "Run this as root (sudo or doas is not installed): it needs to read the partition tables."
  tty_ready
  say "Reading the disks needs administrator rights; nothing is changed before you confirm."
  $LX_SUDO true </dev/tty || die "Administrator rights were not granted."
}

# Records ('|'-separated), one per line:
#   D|disk|bytes|removable|readonly|transport|hotplug|model|serial|table
#   P|disk|part|bytes|parttype|fstype|label|partlabel|mountpoint
#   U|disk|system or data|mountpoint   (anything on the disk that is in use)
lx_lsblk() {
  as_root lsblk -P -b -o NAME,PKNAME,TYPE,SIZE,RM,RO,TRAN,HOTPLUG,MODEL,SERIAL,PTTYPE,PARTTYPE,FSTYPE,LABEL,PARTLABEL,MOUNTPOINT |
    awk -v sys="$LX_SYSTEM_MOUNTS" '
      function v(k,   s) {
        if (!match($0, "(^| )" k "=\"[^\"]*\"")) return ""
        s = substr($0, RSTART, RLENGTH); sub(/^ ?[A-Z]+="/, "", s); sub(/"$/, "", s)
        gsub(/\\x20/, " ", s); gsub(/\|/, "/", s); gsub(/^ +| +$/, "", s)
        return s
      }
      {
        name = v("NAME"); type = v("TYPE"); pk = v("PKNAME"); mp = v("MOUNTPOINT")
        if (type == "disk") top[name] = name
        else if (pk != "" && (pk in top)) top[name] = top[pk]
        else next
        d = top[name]
        if (type == "disk")
          printf "D|%s|%s|%s|%s|%s|%s|%s|%s|%s\n", name, v("SIZE"), v("RM"), v("RO"), v("TRAN"), v("HOTPLUG"), v("MODEL"), v("SERIAL"), v("PTTYPE")
        else if (type == "part" && pk == d)
          printf "P|%s|%s|%s|%s|%s|%s|%s|%s\n", d, name, v("SIZE"), tolower(v("PARTTYPE")), v("FSTYPE"), v("LABEL"), v("PARTLABEL"), mp
        if (mp != "") printf "U|%s|%s|%s\n", d, (index(sys, " " mp " ") ? "system" : "data"), mp
      }
    '
}

# Free areas of a GPT disk from its partition table, aligned to 1 MiB:
#   G|disk|start|bytes   every area of 1 GiB or more
#   A|part|bytes         the free area right after a partition
lx_gaps() {
  as_root sfdisk -d "/dev/$1" 2>/dev/null | awk -v disk="$1" '
    /^label:/ { label = $2 }
    /^first-lba:/ { first = $2 }
    /^last-lba:/ { last = $2 }
    /^sector-size:/ { ss = $2 }
    /^\/dev\// {
      n++; dev[n] = $1; sub(/.*\//, "", dev[n])
      s = $0; sub(/.*start= */, "", s); sub(/[ ,].*/, "", s); st[n] = s + 0
      z = $0; sub(/.*size= */, "", z); sub(/[ ,].*/, "", z); sz[n] = z + 0
    }
    END {
      if (label != "gpt" || first == "" || last == "") exit
      if (!ss) ss = 512
      for (i = 2; i <= n; i++)
        for (j = i; j > 1 && st[j - 1] > st[j]; j--) {
          t = st[j]; st[j] = st[j - 1]; st[j - 1] = t
          t = sz[j]; sz[j] = sz[j - 1]; sz[j - 1] = t
          t = dev[j]; dev[j] = dev[j - 1]; dev[j - 1] = t
        }
      prev = first
      for (i = 1; i <= n + 1; i++) {
        nxt = (i <= n) ? st[i] : last + 1
        a = int((prev * ss + 1048575) / 1048576) * 1048576
        b = int(nxt * ss / 1048576) * 1048576
        g = b > a ? b - a : 0
        if (i > 1) printf "A|%s|%.0f\n", dev[i - 1], g
        if (g >= 1073741824) printf "G|%s|%.0f|%.0f\n", disk, a, g
        if (i <= n && st[i] + sz[i] > prev) prev = st[i] + sz[i]
      }
    }
  '
}

# The smallest safe size of an unmounted NTFS or ext4 file system:
#   M|bytes  or  R|reason it must not be resized
lx_fs_min() {
  case $2 in
    ntfs)
      command -v ntfsresize >/dev/null 2>&1 || {
        echo "R|ntfsresize (ntfs-3g) is not installed to check it"
        return
      }
      out=$(as_root ntfsresize --info --no-action "/dev/$1" 2>&1)
      st=$?
      case $out in
        *hibernated*) echo "R|Windows is hibernated or uses Fast Startup; in Windows hold Shift while choosing Shut down" ;;
        *"journal file is unclean"*) echo "R|Windows was not shut down fully; in Windows hold Shift while choosing Shut down" ;;
        *"scheduled for check"* | *inconsistent*) echo "R|it needs a disk check first: run chkdsk /f in Windows" ;;
        *)
          min=$(printf '%s\n' "$out" | sed -n 's/^You might resize at \([0-9][0-9]*\) bytes.*/\1/p' | head -n 1)
          if [ "$st" -eq 0 ] && [ -n "$min" ]; then echo "M|$min"; else echo "R|ntfsresize could not check it"; fi
          ;;
      esac
      ;;
    ext4)
      if ! command -v dumpe2fs >/dev/null 2>&1 || ! command -v resize2fs >/dev/null 2>&1; then
        echo "R|e2fsprogs is not installed to check it"
        return
      fi
      hdr=$(as_root dumpe2fs -h "/dev/$1" 2>/dev/null) || {
        echo "R|it could not be read"
        return
      }
      state=$(printf '%s\n' "$hdr" | sed -n 's/^Filesystem state: *//p')
      bs=$(printf '%s\n' "$hdr" | sed -n 's/^Block size: *\([0-9][0-9]*\).*/\1/p')
      case $(printf '%s\n' "$hdr" | sed -n 's/^Filesystem features: *//p') in
        *needs_recovery*)
          echo "R|it was not unmounted cleanly; check it with fsck first"
          return
          ;;
      esac
      [ "$state" = clean ] || {
        echo "R|it is not clean ($state); check it with fsck first"
        return
      }
      blocks=$(as_root resize2fs -P "/dev/$1" 2>/dev/null | sed -n 's/^Estimated minimum size of the filesystem: *\([0-9][0-9]*\).*/\1/p')
      if [ -n "$blocks" ] && [ -n "$bs" ]; then echo "M|$((blocks * bs))"; else echo "R|resize2fs could not estimate its size"; fi
      ;;
  esac
}

# Iterate over records: "for r in $(lx_recs D)" with IFS set to a newline.
lx_recs() { printf '%s\n' "$LX_SCAN" | grep "^$1|"; }

lx_field() { printf '%s\n' "$1" | cut -d'|' -f"$2"; }

lx_part_desc() {
  pd_name=$(lx_field "$1" 3) pd_size=$(lx_field "$1" 4) pd_type=$(lx_field "$1" 5) pd_fs=$(lx_field "$1" 6)
  pd_what=$(lx_field "$1" 7)
  [ -n "$pd_what" ] || pd_what=$(lx_field "$1" 8)
  if [ "$pd_type" = "$LX_ESP" ]; then
    printf 'EFI'
    return
  fi
  printf '%s %s%s' "${pd_what:-$pd_name}" "$(human "$pd_size")" "${pd_fs:+ $pd_fs}"
  [ -z "$(lx_field "$1" 9)" ] || printf ', in use'
}

lx_detect() {
  LX_UEFI=0
  [ ! -d "$ROT_ROOT/sys/firmware/efi" ] || LX_UEFI=1
  LX_SB=unknown
  sbvar=$ROT_ROOT/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-e3d3e7e3a3e9
  if [ -r "$sbvar" ]; then
    case $(od -An -tu1 -j4 -N1 "$sbvar" 2>/dev/null | tr -d ' ') in
      1) LX_SB=on ;;
      0) LX_SB=off ;;
    esac
  fi
  vendor=$(cat "$ROT_ROOT/sys/class/dmi/id/sys_vendor" 2>/dev/null)
  product=$(cat "$ROT_ROOT/sys/class/dmi/id/product_name" 2>/dev/null)
  LX_MACHINE=$(printf '%s %s' "$vendor" "$product" | sed 's/^ *//; s/ *$//')
  LX_OS=$(sed -n 's/^PRETTY_NAME=//p' "$ROT_ROOT/etc/os-release" 2>/dev/null | tr -d '"')

  LX_SCAN=$(lx_lsblk) || die "Could not list the disks (lsblk)."
  LX_INTERNAL='' LX_STICKS='' LX_DISKS_ESP=''
  oldifs=$IFS
  IFS=$LX_NL
  for r in $(lx_recs D); do
    d=$(lx_field "$r" 2) size=$(lx_field "$r" 3) rm=$(lx_field "$r" 4) ro=$(lx_field "$r" 5)
    tran=$(lx_field "$r" 6) table=$(lx_field "$r" 10)
    case $d in zram* | loop* | sr* | ram* | nbd*) continue ;; esac
    [ "$ro" = 0 ] && [ "${size:-0}" -gt 0 ] || continue
    if [ "$rm" = 1 ] || [ "$tran" = usb ]; then
      printf '%s\n' "$LX_SCAN" | grep -q "^U|$d|system|" || LX_STICKS="$LX_STICKS$d$LX_NL"
    elif [ "$table" = gpt ]; then
      LX_INTERNAL="$LX_INTERNAL$d$LX_NL"
      if printf '%s\n' "$LX_SCAN" | grep -q "^P|$d|[^|]*|[^|]*|$LX_ESP|"; then
        LX_DISKS_ESP="$LX_DISKS_ESP$d$LX_NL"
      fi
    fi
  done
  IFS=$oldifs
}

# Chooses where Rot goes: the largest free area on a disk with an EFI
# system partition, else the partition that can give up the most room.
lx_decide() {
  LX_ROUTE=usb LX_REASON='' LX_REFUSED=''
  if [ "$LX_UEFI" = 0 ]; then
    LX_REASON="This PC started in legacy BIOS mode; Rot needs UEFI. Start the stick in UEFI mode."
    return
  fi
  if [ -z "$LX_DISKS_ESP" ]; then
    LX_REASON="No internal disk has an EFI system partition to share."
    return
  fi
  best=0
  oldifs=$IFS
  IFS=$LX_NL
  LX_GAPS=
  for d in $LX_DISKS_ESP; do
    LX_GAPS="$LX_GAPS$(lx_gaps "$d")$LX_NL"
  done
  for g in $(printf '%s' "$LX_GAPS" | grep '^G|'); do
    bytes=$(lx_field "$g" 4)
    if [ "$bytes" -ge "$LX_NEED" ] && [ "$bytes" -gt "$best" ]; then
      best=$bytes
      LX_ROUTE=inplace LX_KIND=free LX_DISK=$(lx_field "$g" 2) LX_ROOM=$bytes
    fi
  done
  if [ "$LX_ROUTE" = usb ]; then
    for p in $(lx_recs P); do
      d=$(lx_field "$p" 2) part=$(lx_field "$p" 3) size=$(lx_field "$p" 4) fs=$(lx_field "$p" 6) mp=$(lx_field "$p" 9)
      printf '%s' "$LX_DISKS_ESP" | grep -qx "$d" || continue
      [ -n "$fs" ] || fs=$(as_root blkid -o value -s TYPE "/dev/$part" 2>/dev/null)
      case $fs in
        ntfs | ext4) ;;
        BitLocker | crypto_LUKS | LVM2_member | btrfs | xfs | zfs_member)
          LX_REFUSED="$LX_REFUSED$part ($fs): Rot never resizes $fs$LX_NL"
          continue
          ;;
        *) continue ;;
      esac
      if [ -n "$mp" ] || findmnt -rn -S "/dev/$part" >/dev/null 2>&1; then
        LX_REFUSED="$LX_REFUSED$part ($fs): it is in use by the running system$LX_NL"
        continue
      fi
      res=$(lx_fs_min "$part" "$fs")
      case $res in
        R\|*)
          LX_REFUSED="$LX_REFUSED$part ($fs): ${res#R|}$LX_NL"
          continue
          ;;
      esac
      min=${res#M|}
      after=$(printf '%s' "$LX_GAPS" | grep "^A|$part|" | cut -d'|' -f3)
      room=$((size - min - LX_KEEP + ${after:-0}))
      if [ "$room" -lt "$LX_NEED" ]; then
        LX_REFUSED="$LX_REFUSED$part ($fs): only $(human $((room > 0 ? room : 0))) could be freed$LX_NL"
      elif [ "$room" -gt "$best" ]; then
        best=$room
        LX_ROUTE=inplace LX_KIND=shrink LX_DISK=$d LX_ROOM=$room LX_PART=$part LX_PART_KEEP=$((min + LX_KEEP))
        LX_PART_DESC=$(lx_part_desc "$p")
      fi
    done
  fi
  IFS=$oldifs
  [ "$LX_ROUTE" = inplace ] || LX_REASON="No internal disk has $(human "$LX_NEED") free, and nothing can be shrunk safely."
}

lx_disk_desc() {
  r=$(lx_recs D | grep "^D|$1|")
  printf '%s, %s%s' "$1" "$(human "$(lx_field "$r" 3)")" "$(lx_field "$r" 8 | sed 's/^./ &/')"
}

lx_plan_common() {
  plan_title "Rot $ROT_VERSION for this PC"
  [ -z "$LX_MACHINE" ] || plan_row Computer "$LX_MACHINE" detected
  if [ "$LX_UEFI" = 1 ]; then
    plan_row Firmware "UEFI, Secure Boot $LX_SB" detected
    [ "$LX_SB" != on ] || plan_note "Turn Secure Boot off in the firmware settings before starting Rot: its boot loader is not signed."
  else
    plan_row Firmware "legacy BIOS" detected
  fi
  [ -z "$LX_OS" ] || plan_row Running "$LX_OS" detected
}

lx_plan_inplace() {
  lx_plan_common
  oldifs=$IFS
  IFS=$LX_NL
  for d in $LX_INTERNAL; do
    parts=
    for p in $(lx_recs P | grep "^P|$d|"); do
      case $LX_HIDDEN_TYPES in *" $(lx_field "$p" 5) "*) continue ;; esac
      parts="$parts${parts:+, }$(lx_part_desc "$p")"
    done
    plan_row Disk "$(lx_disk_desc "$d")" detected
    [ -z "$parts" ] || plan_note "$parts"
  done
  IFS=$oldifs
  if [ "$LX_KIND" = free ]; then
    plan_row "Rot goes" "into $(human "$LX_ROOM") of free space on $LX_DISK" default \
      "Nothing that is there now is moved or resized."
  else
    plan_row "Rot goes" "into up to $(human "$LX_ROOM") taken from $LX_PART_DESC" default \
      "$LX_PART keeps at least $(human "$LX_PART_KEEP"); the Rot installer shows exact sizes first."
  fi
  plan_row Boot "Rot's boot menu lists Rot and the systems already here" ""
  lx_plan_download
  plan_row Next "The Rot installer opens here" "" \
    "It asks for a name and password and shows every disk change before making it."
  plan_end
}

lx_plan_download() {
  plan_row Download "$ROT_PC_ISO, $(human "$ROT_PC_ISO_SIZE")" "" \
    "Checked against its SHA-256 before use."
}

lx_stick_desc() {
  r=$(lx_recs D | grep "^D|$1|")
  printf '%-8s %s%s' "$1" "$(human "$(lx_field "$r" 3)")" "$(lx_field "$r" 8 | sed 's/^./  &/')"
  printf '%s\n' "$LX_SCAN" | grep -q "^U|$1|" && printf ' (mounted; it is unmounted first)'
  [ "$(lx_field "$r" 3)" -ge "$ROT_PC_ISO_SIZE" ] || printf ' (too small)'
}

lx_plan_usb() {
  lx_plan_common
  plan_row Install "with a USB installer" "${1:-default}" "$LX_REASON"
  if [ -z "$LX_STICKS" ]; then
    plan_row "USB stick" "none plugged in ($(human "$ROT_PC_ISO_SIZE") or larger; it is erased)" detected
  else
    oldifs=$IFS
    IFS=$LX_NL
    for s in $LX_STICKS; do
      plan_row "USB stick" "$(lx_stick_desc "$s")" detected
    done
    IFS=$oldifs
  fi
  if [ -n "$LX_REFUSED" ] && [ "$LX_UEFI" = 1 ]; then
    printf '%s' "$LX_REFUSED" | while IFS= read -r line; do
      plan_row Untouched "$line" detected
    done
  fi
  lx_plan_download
  plan_end
}

lx_pick_stick() {
  while :; do
    if [ -z "$LX_STICKS" ]; then
      ask "Plug in a USB stick and press Enter, or type q to quit:"
      [ "$ROT_ANSWER" != q ] || die "Quit."
      lx_detect
      lx_plan_usb chosen
      continue
    fi
    ask "Type the name of the stick to erase and write Rot to (such as $(printf '%s' "$LX_STICKS" | head -n 1)), or q to quit:"
    pick=${ROT_ANSWER#/dev/}
    [ "$pick" != q ] || die "Quit."
    if [ -n "$pick" ] && printf '%s' "$LX_STICKS" | grep -qx "$pick"; then
      size=$(lx_field "$(lx_recs D | grep "^D|$pick|")" 3)
      if [ "$size" -ge "$ROT_PC_ISO_SIZE" ]; then
        LX_STICK=$pick
        LX_STICK_ID=$(lx_recs D | grep "^D|$pick|")
        return 0
      fi
      warn "$pick is smaller than the image ($(human "$ROT_PC_ISO_SIZE"))."
    else
      warn "\"$ROT_ANSWER\" is not one of the USB sticks listed above."
    fi
  done
}

lx_download() {
  check_power
  base=${ROT_DOWNLOAD_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}}
  work_dir "${base%/}/rot-install-$ROT_VERSION"
  [ -f "$ROT_WORK/$ROT_PC_ISO" ] || need_space "$ROT_WORK" $((ROT_PC_ISO_SIZE + 100 * MIB))
  fetch_verified "$ROT_SITE/$ROT_PC_ISO" "$ROT_PC_ISO_SHA256" "$ROT_WORK/$ROT_PC_ISO" "$ROT_PC_ISO_SIZE"
  LX_ISO=$ROT_WORK/$ROT_PC_ISO
}

lx_write_usb() {
  d=$LX_STICK
  LX_SCAN=$(lx_lsblk) || die "Could not list the disks (lsblk)."
  [ "$(lx_recs D | grep "^D|$d|")" = "$LX_STICK_ID" ] ||
    die "/dev/$d changed since it was chosen (unplugged or replaced). Run the command again."
  ! printf '%s\n' "$LX_SCAN" | grep -q "^U|$d|system|" ||
    die "/dev/$d holds the running system."
  oldifs=$IFS
  IFS=$LX_NL
  for u in $(printf '%s\n' "$LX_SCAN" | grep "^U|$d|" | sort -t'|' -k4 -r); do
    mp=$(lx_field "$u" 4)
    as_root umount "$mp" || die "Could not unmount $mp from /dev/$d. Close what uses it and run the command again."
  done
  IFS=$oldifs
  ROT_CHANGED=1
  step "Writing Rot to /dev/$d"
  if dd --version 2>/dev/null | grep -q GNU; then
    as_root dd if="$LX_ISO" of="/dev/$d" bs=4M conv=fsync oflag=direct status=progress ||
      die "Writing to /dev/$d failed. The stick may be faulty or write-protected."
  else
    # shellcheck disable=SC2016
    as_root sh -c 'cat "$1" >"$2" && sync' rot-write "$LX_ISO" "/dev/$d" ||
      die "Writing to /dev/$d failed. The stick may be faulty or write-protected."
  fi
  as_root sync
  as_root blockdev --flushbufs "/dev/$d" 2>/dev/null
  step "Reading the stick back to check it"
  got=$(as_root head -c "$ROT_PC_ISO_SIZE" "/dev/$d" | sha256_stream)
  [ "$got" = "$ROT_PC_ISO_SHA256" ] ||
    die "What the stick reads back does not match the image. The stick may be faulty; try another one."
  done_ "The USB installer is written and checked."
  if command -v eject >/dev/null 2>&1; then
    as_root eject "/dev/$d" 2>/dev/null
  elif command -v udisksctl >/dev/null 2>&1; then
    udisksctl power-off -b "/dev/$d" >/dev/null 2>&1
  fi
  work_finished
  blank
  say "Start the PC from the stick: open the boot menu right after power-on (often"
  say "F12, F11, F10 or Esc) and choose the stick's UEFI entry. The Rot installer"
  say "starts by itself and can use a whole disk or the free space on one."
}

# Runs inside a private mount namespace as root: everything mounted here
# disappears with the namespace. The image's store is a read-only squashfs
# under a tmpfs overlay at /nix/store of a tmpfs root, registered the way
# the live image registers it at boot (iso-image.nix: register-nix-paths),
# and rot-install starts from the image's system in a chroot.
# shellcheck disable=SC2016
LX_NS_SCRIPT='
set -u
iso=$1 R=$2 term=$3 nocolor=$4 logdir=$5
fail() { echo "rot: $*" >&2; exit 97; }
mount -t tmpfs -o mode=0755 rot-installer "$R" || fail "could not create a temporary root"
cd "$R" || fail "could not enter the temporary root"
mkdir -p iso ro rw/store rw/work nix/store nix/var/nix dev proc sys run tmp etc mnt bin usr/bin root var/tmp var/empty var/log/rot
mount -t iso9660 -o loop,ro "$iso" iso || fail "could not open the image (no ISO 9660 or loop device support in this kernel)"
[ -f iso/nix-store.squashfs ] || fail "the image has no nix-store.squashfs"
mount -t squashfs -o loop,ro iso/nix-store.squashfs ro || fail "could not open the store in the image (no squashfs support in this kernel)"
mount -t overlay overlay -o "lowerdir=$R/ro,upperdir=$R/rw/store,workdir=$R/rw/work" nix/store ||
  fail "could not make the store writable (no overlayfs support in this kernel)"
top=$(sed -n "s|.* init=\(/nix/store/[^ ]*\)/init.*|\1|p" iso/EFI/BOOT/grub.cfg 2>/dev/null | head -n 1)
[ -n "$top" ] && [ -x "$R$top/sw/bin/rot-install" ] || fail "the image does not contain rot-install"
etc=$(readlink "$R$top/etc") && [ -d "$R$etc" ] || fail "the image system has no /etc"
cp -RP "$R$etc/." etc/ || fail "could not prepare /etc"
rm -f etc/resolv.conf etc/mtab etc/passwd etc/group etc/shadow etc/static
ln -s "$etc" etc/static
ln -s ../proc/self/mounts etc/mtab
cat /etc/resolv.conf >etc/resolv.conf 2>/dev/null || :
touch etc/NIXOS
{
  echo "root:x:0:0:System administrator:/root:/run/current-system/sw/bin/bash"
  i=1
  while [ "$i" -le 32 ]; do
    echo "nixbld$i:x:$((30000 + i)):30000:Nix build user $i:/var/empty:/run/current-system/sw/bin/nologin"
    i=$((i + 1))
  done
} >etc/passwd
members=$(i=1; while [ "$i" -le 32 ]; do printf "nixbld%s," "$i"; i=$((i + 1)); done)
printf "root:x:0:\nnixbld:x:30000:%s\nnogroup:x:65534:\n" "${members%,}" >etc/group
echo "root:!:1::::::" >etc/shadow
chmod 0600 etc/shadow
mount -t proc proc proc || fail "could not mount /proc"
mount --rbind /sys sys || fail "could not bind /sys"
mount --rbind /dev dev || fail "could not bind /dev"
mount -t tmpfs -o mode=0755 run run || fail "could not mount /run"
if [ -d /run/udev ]; then mkdir -p run/udev && mount --bind /run/udev run/udev; fi
mount -t tmpfs -o mode=1777 tmp tmp || fail "could not mount /tmp"
mount --bind "$logdir" var/log/rot || fail "could not keep the log in $logdir"
ln -s "$top" run/current-system
ln -s "$top/sw/bin/sh" bin/sh
ln -s "$top/sw/bin/env" usr/bin/env
chroot "$R" "$top/sw/bin/nix-store" --load-db <nix/store/nix-path-registration || fail "could not register the store of the image"
chroot "$R" "$top/sw/bin/nix-env" -p /nix/var/nix/profiles/system --set "$top" >/dev/null || fail "could not register the system of the image"
exec chroot "$R" "$top/sw/bin/env" -i HOME=/root USER=root LOGNAME=root TERM="$term" ${nocolor:+NO_COLOR=1} \
  LANG=C.UTF-8 PATH=/run/current-system/sw/bin \
  LOCALE_ARCHIVE=/run/current-system/sw/lib/locale/locale-archive \
  TERMINFO_DIRS=/run/current-system/sw/share/terminfo \
  NIX_SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt \
  /run/current-system/sw/bin/rot-install --in-place --log /var/log/rot/install.log
'

lx_run_inplace() {
  for c in unshare mount chroot; do
    as_root sh -c "command -v $c" >/dev/null 2>&1 || die "This needs the program '$c' (util-linux/coreutils) for root."
  done
  mnt=$(as_root mktemp -d /tmp/rot-installer.XXXXXX) || die "Could not create a temporary folder."
  step "Starting the Rot installer from the image"
  as_root unshare -m --propagation private sh -c "$LX_NS_SCRIPT" rot-installer \
    "$LX_ISO" "$mnt" "${TERM:-linux}" "${NO_COLOR:-}" "$ROT_WORK" </dev/tty >/dev/tty 2>/dev/tty
  status=$?
  as_root rmdir "$mnt" 2>/dev/null
  case $status in
    0)
      work_finished
      done_ "The Rot installer has finished."
      ;;
    97)
      die "The Rot installer could not be started from the image on this system (see the message above). Make a USB installer instead: run the command again with --usb."
      ;;
    *)
      ROT_CHANGED=1
      die "The Rot installer stopped (status $status). Its messages above say whether it changed anything; its log is $ROT_WORK/install.log (read it with sudo). Run the command again to retry."
      ;;
  esac
}

linux_main() {
  ROT_POWER=linux_power_source
  [ "$ROT_MAINTAIN" = 0 ] || die "--maintain is for Macs. On a PC, run 'rot-install' from the USB installer to repair Rot."
  case $(uname -m) in
    x86_64 | amd64) ;;
    aarch64 | arm64)
      if grep -qs apple "$ROT_ROOT/proc/device-tree/compatible"; then
        die "This is a Mac with Apple silicon. Install Rot from macOS: run the same command there."
      fi
      die "Rot for PCs needs an x86-64 processor; this one is $(uname -m)."
      ;;
    *) die "Rot for PCs needs an x86-64 processor; this one is $(uname -m)." ;;
  esac
  PATH=$PATH:/usr/sbin:/sbin
  need_cmd lsblk sfdisk findmnt blkid awk sed od curl
  lx_root
  step "Looking at this PC (read only)"
  lx_detect
  lx_decide
  if [ "$ROT_FORCE_USB" = 1 ] && [ "$LX_ROUTE" = inplace ]; then
    LX_ROUTE=usb LX_REASON="You asked for a USB installer."
  fi
  if [ "$LX_ROUTE" = inplace ]; then
    lx_plan_inplace
    [ "$ROT_DRY_RUN" = 0 ] || exit 0
    tty_ready
    while :; do
      ask "Press Enter to download and start the Rot installer, type u for a USB installer instead, or q to quit:"
      case $ROT_ANSWER in
        '') break ;;
        q | Q) say "Quit. Nothing was changed."; exit 0 ;;
        u | U)
          LX_ROUTE=usb LX_REASON="You asked for a USB installer."
          lx_plan_usb chosen
          break
          ;;
        *) warn "Press Enter, or type u or q." ;;
      esac
    done
    if [ "$LX_ROUTE" = inplace ]; then
      lx_download
      lx_run_inplace
      return
    fi
  else
    lx_plan_usb
    [ "$ROT_DRY_RUN" = 0 ] || exit 0
    tty_ready
  fi
  need_cmd blockdev head
  lx_pick_stick
  lx_download
  lx_write_usb
}
