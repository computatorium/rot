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
LX_NL=$ROT_NL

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
#   P|disk|part|bytes|parttype|fstype|label|partlabel|mountpoint|partuuid
#   U|disk|system or data|mountpoint   (anything on the disk that is in use)
lx_lsblk() {
  as_root lsblk -P -b -o NAME,PKNAME,TYPE,SIZE,RM,RO,TRAN,HOTPLUG,MODEL,SERIAL,PTTYPE,PARTTYPE,PARTUUID,FSTYPE,LABEL,PARTLABEL,MOUNTPOINT |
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
          printf "P|%s|%s|%s|%s|%s|%s|%s|%s|%s\n", d, name, v("SIZE"), tolower(v("PARTTYPE")), v("FSTYPE"), v("LABEL"), v("PARTLABEL"), mp, tolower(v("PARTUUID"))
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
      case $ROT_ANSWER in q | Q) say "Quit. Nothing was changed."; exit 0 ;; esac
      lx_detect
      lx_plan_usb chosen
      continue
    fi
    ask "Type the name of the stick to erase and write Rot to (such as $(printf '%s' "$LX_STICKS" | head -n 1)), or q to quit:"
    pick=${ROT_ANSWER#/dev/}
    case $pick in q | Q) say "Quit. Nothing was changed."; exit 0 ;; esac
    if [ -n "$pick" ] && printf '%s' "$LX_STICKS" | grep -qxF "$pick"; then
      LX_STICK_ID=$(lx_recs D | awk -F'|' -v n="$pick" '$2 == n')
      if [ "$(lx_field "$LX_STICK_ID" 3)" -ge "$ROT_PC_ISO_SIZE" ]; then
        LX_STICK=$pick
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
  fetch_verified "$ROT_PC_ISO_URL" "$ROT_PC_ISO_SHA256" "$ROT_WORK/$ROT_PC_ISO" "$ROT_PC_ISO_SIZE"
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

# Removing Rot from a PC, from the other system or a live USB. Rot is found
# by what rot-install gives it beside another system: a FAT XBOOTLDR
# partition named rot-boot and labelled ROTBOOT, directly followed by the
# x86-64 root partition named rot (ext4 labelled rot, or LUKS), whose boot
# entries are titled Rot. On the shared EFI system partition only what Rot
# put there is removed, and only the firmware entries that start Rot.

LX_XBOOT=bc13c2ff-59e6-4262-a352-b275fd6f7172
LX_ROOT86=4f68bce3-e8cd-4db1-96e7-fbcaf984b709
LX_SDBOOT=/efi/systemd/systemd-bootx64.efi
LX_FALLBACK=/efi/boot/bootx64.efi
LX_MOUNTS=

# The sectors of a disk's partitions:  S|part|start|size|sector size
lx_sectors() {
  as_root sfdisk -d "/dev/$1" 2>/dev/null | awk '
    /^sector-size:/ { ss = $2 }
    /^\/dev\// {
      n++; dev[n] = $1; sub(/.*\//, "", dev[n])
      s = $0; sub(/.*start= */, "", s); sub(/[ ,].*/, "", s); st[n] = s
      z = $0; sub(/.*size= */, "", z); sub(/[ ,].*/, "", z); sz[n] = z
    }
    END { for (i = 1; i <= n; i++) printf "S|%s|%s|%s|%s\n", dev[i], st[i], sz[i], (ss ? ss : 512) }
  '
}

lx_part() { lx_recs P | grep "^P|[^|]*|$1|"; }
lx_sect() { printf '%s\n' "$LX_SECT" | grep "^S|$1|"; }
lx_partnum() { printf '%s\n' "${1##*[!0-9]}"; }
lx_has_word() { case " $1 " in *" $2 "*) return 0 ;; esac; return 1; }
lx_cap() { printf '%s' "$1" | awk '{ print toupper(substr($0, 1, 1)) substr($0, 2) }'; }
lx_list() { printf '%s' "$1" | paste -sd, - | sed 's/,/, /g'; }

# Why a partition must not be changed now; nothing when it may be.
lx_in_use() {
  iu_mp=$(lx_field "$(lx_part "$1")" 9)
  if [ -n "$iu_mp" ]; then
    echo "it is mounted at $iu_mp"
  elif findmnt -rn -S "/dev/$1" >/dev/null 2>&1; then
    echo "it is mounted"
  elif [ -n "$(ls -A "$ROT_ROOT/sys/class/block/$1/holders" 2>/dev/null)" ]; then
    echo "it is open (an unlocked encrypted volume or a volume group)"
  fi
}

lx_unmount_all() {
  while IFS= read -r um; do
    [ -z "$um" ] || { as_root umount "$um" && as_root rmdir "$um"; } 2>/dev/null
  done <<EOF
$LX_MOUNTS
EOF
  LX_MOUNTS=
}

# lx_mount PART OPTIONS: mounts a FAT partition on a new private folder, LX_M.
lx_mount() {
  LX_M=$(as_root mktemp -d "${TMPDIR:-/tmp}/rot-uninstall.XXXXXX") || die "Could not create a temporary folder."
  if ! as_root mount -t vfat -o "$2,nodev,nosuid,noexec" "/dev/$1" "$LX_M"; then
    as_root rmdir "$LX_M"
    return 1
  fi
  LX_MOUNTS="$LX_M$LX_NL$LX_MOUNTS"
}

# The path below DIR that matches PATH, ignoring case as FAT does.
lx_ci() {
  ci_p=$1 ci_rest=${2#/}
  while [ -n "$ci_p" ] && [ -n "$ci_rest" ]; do
    ci_n=${ci_rest%%/*}
    case $ci_rest in */*) ci_rest=${ci_rest#*/} ;; *) ci_rest= ;; esac
    ci_p=$(as_root find "$ci_p" -mindepth 1 -maxdepth 1 -iname "$ci_n" 2>/dev/null | head -n 1)
  done
  [ -n "$ci_p" ] && printf '%s\n' "$ci_p"
}

# lx_ls DIR [PATTERN]: what DIR holds, one path per line.
lx_ls() {
  [ -n "$1" ] || return 0
  if [ -n "${2:-}" ]; then
    as_root find "$1" -mindepth 1 -maxdepth 1 -iname "$2" 2>/dev/null | sort
  else
    as_root find "$1" -mindepth 1 -maxdepth 1 2>/dev/null | sort
  fi
}

lx_title() { as_root sed -n 's/^title[[:space:]]*//p' "$1" 2>/dev/null | head -n 1; }

# Finds Rot: LX_RB (boot partition), LX_RR (root), LX_RDISK. LX_WHOLE lists
# disks Rot fills alone, LX_ODD what looks like Rot but is not laid out the
# way rot-install lays it out.
lx_un_find() {
  LX_RB='' LX_RR='' LX_RDISK='' LX_WHOLE='' LX_ODD='' LX_SECT=''
  oldifs=$IFS
  IFS=$LX_NL
  for d in $LX_INTERNAL; do
    LX_SECT="$LX_SECT$(lx_sectors "$d")$LX_NL"
  done
  for d in $LX_INTERNAL; do
    parts=$(lx_recs P | grep "^P|$d|")
    marked=$(printf '%s\n' "$parts" | awk -F'|' '$7 == "ROTBOOT" || $8 == "rot-boot" || $8 == "rot" || ($7 == "rot" && $6 == "ext4") { print $3 }')
    [ -n "$marked" ] || continue
    if [ "$(printf '%s\n' "$parts" | grep -c .)" = 2 ] &&
      printf '%s\n' "$parts" | head -n 1 | grep -q "^P|$d|[^|]*|[^|]*|$LX_ESP|[^|]*|[^|]*|ESP|" &&
      printf '%s\n' "$parts" | tail -n 1 | grep -q "^P|$d|[^|]*|[^|]*|$LX_ROOT86|[^|]*|[^|]*|rot|"; then
      LX_WHOLE="$LX_WHOLE$d$LX_NL"
      continue
    fi
    xb=$(printf '%s\n' "$parts" | awk -F'|' -v t="$LX_XBOOT" '$5 == t && $6 == "vfat" && $7 == "ROTBOOT" && $8 == "rot-boot" { print $3 }')
    s=
    [ "$(printf '%s' "$xb" | grep -c .)" != 1 ] || s=$(lx_sect "$xb")
    root=
    if [ -n "$s" ]; then
      cand=$(lx_sectors "$d" | awk -F'|' -v n=$(($(lx_field "$s" 3) + $(lx_field "$s" 4))) '$3 == n { print $2 }')
      r=$(lx_part "$cand")
      if [ -n "$cand" ] && [ "$(lx_field "$r" 2)" = "$d" ] && [ "$(lx_field "$r" 5)" = "$LX_ROOT86" ] &&
        [ "$(lx_field "$r" 8)" = rot ]; then
        case $(lx_field "$r" 6)/$(lx_field "$r" 7) in ext4/rot | crypto_LUKS/*) root=$cand ;; esac
      fi
    fi
    if [ -n "$root" ] && [ -z "$LX_RB" ] &&
      [ "$(printf '%s\n' "$marked" | sort)" = "$(printf '%s\n%s\n' "$xb" "$root" | sort)" ]; then
      LX_RB=$xb LX_RR=$root LX_RDISK=$d
    else
      for p in $marked; do
        r=$(lx_part "$p")
        LX_ODD="$LX_ODD$p: $(lx_part_desc "$r"), partition name \"$(lx_field "$r" 8)\"$LX_NL"
      done
    fi
  done
  IFS=$oldifs
}

lx_un_refuse() {
  blank
  say "Something here looks like Rot, but not the way the Rot installer lays it"
  say "out, so nothing is removed automatically:"
  printf '%s\n' "$1" | while IFS= read -r line; do [ -z "$line" ] || say "  $line"; done
  blank
  die "If this is Rot, remove it by hand as Rot's guide docs/uninstall.md explains."
}

# Rot's boot partition must hold only Rot's boot entries (none after an
# installation that did not finish).
lx_un_xboot() {
  lx_mount "$LX_RB" ro || lx_un_refuse "$LX_RB: its FAT file system could not be read"
  LX_ENTRIES=0
  while IFS= read -r e; do
    [ -n "$e" ] || continue
    t=$(lx_title "$e")
    case ${e##*/}/$t in
      nixos-*/Rot | nixos-*/"Rot "*) LX_ENTRIES=$((LX_ENTRIES + 1)) ;;
      *) lx_un_refuse "$LX_RB holds a boot entry that is not Rot's: ${e##*/} (\"$t\")" ;;
    esac
  done <<EOF
$(lx_ls "$(lx_ci "$LX_M" /loader/entries)" '*.conf')
EOF
}

# What changes on the shared EFI system partition, in LX_ACT, one per line:
#   rm|path   rmdir|path (when empty)   cp|from|to   conf|loader.conf
lx_un_esp() {
  E=$LX_EM
  LX_ACT='' LX_KEEP='' LX_LOADERS='' LX_SHARED=0 LX_FB=keep
  LX_WIN=$(lx_ci "$E" /EFI/Microsoft/Boot/bootmgfw.efi) && LX_KEEP=Windows
  while IFS= read -r d; do
    [ -n "$d" ] || continue
    case $(printf '%s' "${d##*/}" | tr '[:upper:]' '[:lower:]') in boot | microsoft | systemd | nixos | linux) continue ;; esac
    for f in shimx64.efi grubx64.efi; do
      if l=$(lx_ci "$d" "$f"); then
        LX_LOADERS="$LX_LOADERS${d##*/}|$l$LX_NL"
        LX_KEEP="$LX_KEEP${LX_KEEP:+, }$(lx_cap "${d##*/}")"
        break
      fi
    done
  done <<EOF
$(lx_ls "$(lx_ci "$E" /EFI)")
EOF
  ents=$(lx_ci "$E" /loader/entries)
  others=
  while IFS= read -r e; do
    [ -n "$e" ] || continue
    case ${e##*/} in
      rot-chainload-*) LX_ACT="${LX_ACT}rm|$e$LX_NL" ;;
      *) others="$others${others:+, }\"$(lx_title "$e")\"" ;;
    esac
  done <<EOF
$(lx_ls "$ents" '*.conf')
EOF
  [ -z "$(lx_ls "$(lx_ci "$E" /EFI/Linux)" '*.efi')" ] || others="$others${others:+, }unified kernel images"
  ! lx_recs P | grep "^P|$LX_RDISK|" | grep -v "^P|$LX_RDISK|$LX_RB|" | grep -q "^P|[^|]*|[^|]*|[^|]*|$LX_XBOOT|" ||
    others="$others${others:+, }another system's extended boot partition"
  sd=$(lx_ci "$E" "$LX_SDBOOT")
  conf=$(lx_ci "$E" /loader/loader.conf)
  if [ -n "$others" ]; then
    LX_SHARED=1
    LX_KEEP="$LX_KEEP${LX_KEEP:+, }systemd-boot with $others"
    if [ -n "$conf" ] && [ -z "$(lx_ls "$ents" 'nixos-*')" ] &&
      as_root grep -Eq '^[[:space:]]*(default|preferred)[[:space:]]+nixos-' "$conf"; then
      LX_ACT="${LX_ACT}conf|$conf$LX_NL"
    fi
    return 0
  fi
  [ -z "$sd" ] || LX_ACT="${LX_ACT}rm|$sd$LX_NL"
  fb=$(lx_ci "$E" "$LX_FALLBACK")
  if [ -n "$sd" ] && [ -n "$fb" ] && as_root cmp -s "$sd" "$fb"; then
    shims=$(printf '%s' "$LX_LOADERS" | grep -i '/shimx64\.efi$')
    if [ -n "$LX_WIN" ]; then
      LX_FB=cp LX_ACT="${LX_ACT}cp|$LX_WIN|$fb$LX_NL"
    elif [ "$(printf '%s' "$shims" | grep -c .)" = 1 ] && lx_ci "$E" /EFI/BOOT/fbx64.efi >/dev/null; then
      LX_FB=cp LX_ACT="${LX_ACT}cp|${shims#*|}|$fb$LX_NL"
    else
      LX_FB=rm LX_ACT="${LX_ACT}rm|$fb$LX_NL"
    fi
  fi
  for f in /loader/loader.conf /loader/random-seed /loader/entries.srel; do
    p=$(lx_ci "$E" "$f") && LX_ACT="${LX_ACT}rm|$p$LX_NL"
  done
  for f in /loader/entries /loader/keys /loader /EFI/systemd /EFI/Linux /EFI/BOOT; do
    p=$(lx_ci "$E" "$f") && LX_ACT="${LX_ACT}rmdir|$p$LX_NL"
  done
}

# The firmware's boot entries:  E|number|partition UUID|path|label
lx_efi_read() {
  ef_out=$(as_root efibootmgr -v 2>/dev/null) || die "Could not read the firmware's boot entries (efibootmgr -v)."
  LX_ORDER=$(printf '%s\n' "$ef_out" | sed -n 's/^BootOrder: *//p' | tr -d ' ' | tr '[:lower:]' '[:upper:]')
  LX_BOOTS=$(printf '%s\n' "$ef_out" | awk '
    /^Boot[0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][* ]/ {
      num = toupper(substr($0, 5, 4)); rest = substr($0, 10); sub(/^ /, "", rest)
      label = rest; sub(/\t.*/, "", label)
      sub(/ +(HD|PciRoot|VenHw|BBS|MAC|Acpi|USB|Uri|FvVol|FvFile)\(.*/, "", label); gsub(/\|/, "/", label)
      guid = ""; path = ""
      if (match(rest, /HD\([0-9]+,GPT,[0-9A-Fa-f-]+/)) { g = substr(rest, RSTART, RLENGTH); sub(/.*,/, "", g); guid = tolower(g) }
      if (match(rest, /File\([^)]*\)/)) path = substr(rest, RSTART + 5, RLENGTH - 6)
      else if (match(rest, /\)\/\\[^ \t)]*/)) path = substr(rest, RSTART + 2, RLENGTH - 2)
      gsub(/\\/, "/", path)
      printf "E|%s|%s|%s|%s\n", num, guid, tolower(path), label
    }
  ')
}

# Which firmware entries start Rot (LX_DEL); which entry starts first
# afterwards (LX_NEXT, with LX_NEWORDER when the boot order changes), or the
# entry to add when none starts another system (LX_CREATE, "label|path").
lx_un_firmware() {
  lx_efi_read
  esp_uuid=$(lx_field "$(lx_part "$LX_ESPP")" 10)
  rot_uuids="$(lx_field "$(lx_part "$LX_RB")" 10) $(lx_field "$(lx_part "$LX_RR")" 10)"
  present=$(lx_recs P | cut -d'|' -f10 | tr '\n' ' ')
  LX_DEL='' LX_NEXT='' LX_NEWORDER='' LX_CREATE='' remain=''
  while IFS= read -r e; do
    g=$(lx_field "$e" 3) path=$(lx_field "$e" 4)
    if { [ -n "$g" ] && lx_has_word "$rot_uuids" "$g"; } ||
      { [ "$LX_SHARED" = 0 ] && [ "$g" = "$esp_uuid" ] && [ "$path" = "$LX_SDBOOT" ]; }; then
      LX_DEL="$LX_DEL$e$LX_NL"
    fi
  done <<EOF
$LX_BOOTS
EOF
  oldifs=$IFS
  IFS=,
  for n in $LX_ORDER; do
    ! printf '%s' "$LX_DEL" | grep -q "^E|$n|" || continue
    remain="$remain${remain:+,}$n"
    [ -z "$LX_NEXT" ] || continue
    e=$(printf '%s\n' "$LX_BOOTS" | grep "^E|$n|")
    g=$(lx_field "$e" 3) path=$(lx_field "$e" 4)
    { [ -n "$g" ] && [ -n "$path" ] && lx_has_word "$present" "$g"; } || continue
    if [ "$g" = "$esp_uuid" ]; then
      if [ "$path" = "$LX_FALLBACK" ] && [ "$LX_FB" = rm ]; then continue; fi
      lx_ci "$LX_EM" "$path" >/dev/null || continue
    fi
    LX_NEXT=$e
  done
  if [ -n "$LX_NEXT" ]; then
    n=$(lx_field "$LX_NEXT" 2)
    new=$n
    for x in $remain; do [ "$x" = "$n" ] || new="$new,$x"; done
    [ "$new" = "$LX_ORDER" ] || LX_NEWORDER=$new
  fi
  IFS=$oldifs
  [ -z "$LX_NEXT" ] || return 0
  if [ -n "$LX_WIN" ]; then
    LX_CREATE="Windows Boot Manager|${LX_WIN#"$LX_EM"}"
  elif [ "$(printf '%s' "$LX_LOADERS" | grep -c .)" = 1 ]; then
    l=${LX_LOADERS%"$LX_NL"}
    LX_CREATE="$(lx_cap "${l%%|*}")|${l#*|"$LX_EM"}"
  elif [ -n "$LX_LOADERS" ]; then
    lx_un_refuse "No firmware boot entry starts another system, and the EFI system partition has several: $(lx_list "$(printf '%s' "$LX_LOADERS" | cut -d'|' -f1)"). It is not clear which should start."
  else
    blank
    say "Rot is the only system this PC can start: its EFI system partition holds no"
    say "other system and no firmware entry starts one."
    die "There is nothing else to boot. To replace Rot, install another system instead; its installer can use Rot's partitions or the whole disk."
  fi
}

# What rot-install recorded on Rot's boot partition in rot/alongside.json:
# the partition UUIDs it created (LX_REC_CREATED) and the partition it
# shrank (LX_REC_UUID, LX_REC_FS, LX_REC_SIZE in bytes; empty when Rot went
# into free space). LX_REC=0 when there is no record.
lx_un_record() {
  LX_REC=0 LX_REC_CREATED='' LX_REC_UUID='' LX_REC_FS='' LX_REC_SIZE=''
  rc_f=$(lx_ci "$LX_M" /rot/alongside.json) || return 0
  rc=$(as_root cat "$rc_f" | tr -d ' \t\r\n' | tr '[:upper:]' '[:lower:]')
  rc_bad="$LX_RB: its record rot/alongside.json cannot be read"
  case $rc in
    *'"created":['*) ;;
    *) lx_un_refuse "$rc_bad" ;;
  esac
  rc_list=${rc#*'"created":['}
  LX_REC_CREATED=$(printf '%s' "${rc_list%%]*}" | tr -d '"' | tr ',' ' ')
  case $rc in
    *'"shrunk":null'*) ;;
    *'"shrunk":{'*)
      rc_obj=${rc#*'"shrunk":{'}
      rc_obj=",${rc_obj%%\}*},"
      LX_REC_UUID=$(printf '%s' "$rc_obj" | sed -n 's/.*,"partuuid":"\([0-9a-f-]*\)",.*/\1/p')
      LX_REC_FS=$(printf '%s' "$rc_obj" | sed -n 's/.*,"fs":"\([a-z0-9]*\)",.*/\1/p')
      LX_REC_SIZE=$(printf '%s' "$rc_obj" | sed -n 's/.*,"original_size_bytes":\([1-9][0-9]*\),.*/\1/p')
      case $LX_REC_FS in ntfs | ext4) ;; *) lx_un_refuse "$rc_bad" ;; esac
      [ -n "$LX_REC_UUID" ] && [ -n "$LX_REC_SIZE" ] || lx_un_refuse "$rc_bad"
      ;;
    *) lx_un_refuse "$rc_bad" ;;
  esac
  for u in "$(lx_field "$(lx_part "$LX_RB")" 10)" "$(lx_field "$(lx_part "$LX_RR")" 10)"; do
    lx_has_word "$LX_REC_CREATED" "$u" ||
      lx_un_refuse "$LX_RB: its record rot/alongside.json does not name partition $u among those the Rot installer created"
  done
  LX_REC=1
}

# The partition right before Rot's boot partition (only free space between).
# With a record, only the partition Rot shrank grows back, by default, to
# its size before; without one, the plan offers to grow that partition into
# all of the freed space. It must be NTFS or ext4, not in use and clean.
lx_un_neighbour() {
  UN_CAN_GROW=0 UN_GROW=0 LX_NB_WHY='' LX_NB=''
  s=$(lx_sect "$LX_RB") r=$(lx_sect "$LX_RR")
  rb_start=$(lx_field "$s" 3) ss=$(lx_field "$s" 5)
  LX_FREED_END=$(($(lx_field "$r" 3) + $(lx_field "$r" 4) - 1))
  LX_FREED=$(((LX_FREED_END + 1 - rb_start) * ss))
  nb=$(lx_sectors "$LX_RDISK" | awk -F'|' -v e="$rb_start" '
    $3 + $4 <= e && $3 + $4 > end { end = $3 + $4; nb = $2 }
    END { print nb }
  ')
  if [ "$LX_REC" = 1 ] && [ -z "$LX_REC_UUID" ]; then
    LX_NB_WHY="The Rot installer put Rot into free space"
    return 0
  fi
  if [ "$LX_REC" = 1 ]; then
    rec=$(lx_recs P | awk -F'|' -v u="$LX_REC_UUID" '$10 == u { print $3 }')
    if [ -z "$rec" ]; then
      LX_NB_WHY="The partition Rot's space was taken from ($LX_REC_UUID) is gone"
      return 0
    elif [ "$rec" != "$nb" ]; then
      LX_NB_WHY="$rec, which Rot's space was taken from, no longer comes right before it"
      return 0
    fi
  elif [ -z "$nb" ]; then
    LX_NB_WHY="No partition comes right before Rot's space"
    return 0
  fi
  LX_NB=$nb
  p=$(lx_part "$LX_NB") n=$(lx_sect "$LX_NB")
  LX_NB_FS=$(lx_field "$p" 6)
  why=$(lx_in_use "$LX_NB")
  case $LX_NB_FS in
    ntfs | ext4) ;;
    *) why="it holds ${LX_NB_FS:-no file system}, which this command does not grow" ;;
  esac
  if [ "$LX_REC" = 1 ] && [ "$LX_NB_FS" != "$LX_REC_FS" ]; then
    why="it holds ${LX_NB_FS:-no file system} now, not $LX_REC_FS as when Rot was installed"
  fi
  if [ -z "$why" ] && [ "$LX_NB_FS" = ext4 ] && ! command -v e2fsck >/dev/null 2>&1; then
    why="e2fsprogs is not installed to grow it"
  fi
  if [ -z "$why" ]; then
    res=$(lx_fs_min "$LX_NB" "$LX_NB_FS")
    case $res in R\|*) why=${res#R|} ;; esac
  fi
  LX_NB_END=$LX_FREED_END
  if [ "$LX_REC" = 1 ] && [ $(($(lx_field "$n" 3) + LX_REC_SIZE / ss - 1)) -lt "$LX_NB_END" ]; then
    LX_NB_END=$(($(lx_field "$n" 3) + LX_REC_SIZE / ss - 1))
  fi
  LX_NB_GAIN=$(((LX_NB_END + 1 - $(lx_field "$n" 3) - $(lx_field "$n" 4)) * ss))
  if [ -z "$why" ] && [ "$LX_NB_GAIN" -le 0 ]; then
    why="it is already as large as before Rot"
  fi
  if [ -n "$why" ]; then
    LX_NB_WHY="$LX_NB before it stays as it is: $why"
    LX_NB=
  else
    UN_CAN_GROW=1 UN_TO=$LX_NB UN_GROW=$LX_REC LX_NB_DESC=$(lx_part_desc "$p")
  fi
}

lx_un_space_row() {
  if [ "$UN_GROW" = 1 ]; then
    if [ "$LX_REC" = 1 ]; then un_why="Rot's space was taken from it; it grows back to its size before."; else un_why="It grows into the space after it."; fi
    plan_row Space "$(human "$LX_NB_GAIN") goes to $LX_NB, $LX_NB_DESC" "$1" \
      "$un_why Type k at the question to leave the space unused."
  elif [ "$UN_CAN_GROW" = 1 ]; then
    if [ "$LX_REC" = 1 ]; then un_why="Rot's space was taken from it."; else un_why="If Rot was installed by shrinking it,"; fi
    plan_row Space "$(human "$LX_FREED") becomes unused space" "${1:-default}" \
      "$LX_NB, $LX_NB_DESC, comes right before it. $un_why type g at the question to give the space back."
  else
    plan_row Space "$(human "$LX_FREED") becomes unused space" detected \
      "$LX_NB_WHY. The other system's partition tools can use it (Windows: Disk Management, Extend Volume)."
  fi
}

lx_un_plan() {
  rb=$(lx_part "$LX_RB") rr=$(lx_part "$LX_RR")
  enc=
  [ "$(lx_field "$rr" 6)" != crypto_LUKS ] || enc=", encrypted"
  plan_title "Remove Rot from this PC"
  [ -z "$LX_MACHINE" ] || plan_row Computer "$LX_MACHINE" detected
  [ -z "$LX_OS" ] || plan_row Running "$LX_OS" detected
  plan_row Rot "$LX_RB boot $(human "$(lx_field "$rb" 4)"), $LX_RR root $(human "$(lx_field "$rr" 4)")$enc" detected \
    "Found by the names and labels the Rot installer gave them (rot-boot, ROTBOOT, rot)."
  [ "$LX_ENTRIES" -gt 0 ] || plan_note "Its boot partition has no boot entries: an installation that did not finish."
  plan_row Erase "$LX_RB and $LX_RR: deleted, with everything on them"
  while IFS='|' read -r a p q; do
    case $a in
      rm) plan_row "EFI files" "remove ${p#"$LX_EM"/}" ;;
      cp) plan_row "EFI files" "${q#"$LX_EM"/} becomes ${p#"$LX_EM"/} again" ;;
      conf) plan_row "EFI files" "${p#"$LX_EM"/}: drop the lines that choose Rot" ;;
    esac
  done <<EOF
$LX_ACT
EOF
  [ -z "$LX_KEEP" ] || plan_row Kept "$LX_KEEP" detected "Their boot files are not touched."
  while IFS='|' read -r _ n _ _ l; do
    [ -z "$n" ] || plan_row "Boot list" "delete \"$l\" (Boot$n), which starts Rot"
  done <<EOF
$LX_DEL
EOF
  if [ -n "$LX_NEXT" ]; then
    plan_row Starts "\"$(lx_field "$LX_NEXT" 5)\" (Boot$(lx_field "$LX_NEXT" 2))" "" \
      "${LX_NEWORDER:+It moves to the front of the firmware boot order.}"
  else
    plan_row Starts "\"${LX_CREATE%%|*}\", from a new firmware entry for ${LX_CREATE#*|}"
  fi
  lx_un_space_row default
  [ -z "$LX_WHOLE" ] || plan_row Also "Rot alone on $(lx_list "$LX_WHOLE"), left untouched" detected
  plan_end
}

lx_un_run() {
  [ -z "$1" ] || say "$1"
  shift
  "$@" || die "This step failed: $*. The steps above it are done; run the command again to finish."
}

lx_un_ids() {
  for p in "$LX_RB" "$LX_RR" $LX_NB; do
    lx_part "$p"
    lx_sect "$p"
  done
}

lx_un_act() {
  check_power
  before=$(lx_un_ids)
  LX_SCAN=$(lx_lsblk) || die "Could not list the disks (lsblk)."
  LX_SECT=$(lx_sectors "$LX_RDISK")
  [ "$before" = "$(lx_un_ids)" ] || die "Rot's partitions changed since the plan was shown. Run the command again."
  for p in "$LX_RB" "$LX_RR"; do
    why=$(lx_in_use "$p")
    [ -z "$why" ] || die "/dev/$p is now in use: $why."
  done
  if [ -n "$LX_ESP_OURS" ]; then
    as_root mount -o remount,rw "$LX_EM" || die "Could not mount the EFI system partition for writing."
  fi
  ROT_CHANGED=1
  step "Firmware boot entries"
  if [ -n "$LX_CREATE" ]; then
    lx_un_run "  add \"${LX_CREATE%%|*}\"" as_root efibootmgr -q -c -d "/dev/$LX_RDISK" -p "$(lx_partnum "$LX_ESPP")" \
      -L "${LX_CREATE%%|*}" -l "$(printf '%s' "${LX_CREATE#*|}" | sed 's|/|\\|g')"
  fi
  while IFS='|' read -r _ n _; do
    [ -z "$n" ] || lx_un_run "  delete Boot$n" as_root efibootmgr -q -b "$n" -B
  done <<EOF
$LX_DEL
EOF
  [ -z "$LX_NEWORDER" ] || lx_un_run "  boot order $LX_NEWORDER" as_root efibootmgr -q -o "$LX_NEWORDER"
  step "Rot's files on the EFI system partition"
  while IFS='|' read -r a p q; do
    case $a in
      rm) lx_un_run "  remove ${p#"$LX_EM"/}" as_root rm -f "$p" ;;
      rmdir) as_root rmdir "$p" 2>/dev/null || : ;;
      cp)
        lx_un_run "  restore ${q#"$LX_EM"/}" as_root cp "$p" "$q.rot-tmp"
        lx_un_run '' as_root mv "$q.rot-tmp" "$q"
        ;;
      conf)
        # shellcheck disable=SC2016
        lx_un_run "  edit ${p#"$LX_EM"/}" as_root sh -c \
          'grep -Ev "^[[:space:]]*(default|preferred)[[:space:]]+nixos-" "$1" >"$1.rot-tmp"; mv "$1.rot-tmp" "$1"' rot-conf "$p"
        ;;
    esac
  done <<EOF
$LX_ACT
EOF
  as_root sync
  lx_unmount_all
  step "Rot's partitions"
  lx_un_run "  erase /dev/$LX_RR and /dev/$LX_RB" as_root wipefs -q -a "/dev/$LX_RR" "/dev/$LX_RB"
  lx_un_run "  delete them from /dev/$LX_RDISK" \
    as_root sfdisk -q --no-reread --delete "/dev/$LX_RDISK" "$(lx_partnum "$LX_RB")" "$(lx_partnum "$LX_RR")"
  as_root partx -d --nr "$(lx_partnum "$LX_RB")" "/dev/$LX_RDISK" 2>/dev/null
  as_root partx -d --nr "$(lx_partnum "$LX_RR")" "/dev/$LX_RDISK" 2>/dev/null
  done_ "Rot is removed."
  [ "$UN_GROW" = 0 ] || lx_un_grow
}

lx_un_grow_hint() {
  case $LX_NB_FS in
    ntfs) echo "in Windows, open Disk Management, right-click the partition and choose Extend Volume" ;;
    *) echo "sudo resize2fs /dev/$LX_NB" ;;
  esac
}

lx_un_grow() {
  why=$(lx_in_use "$LX_NB")
  [ -z "$why" ] || die "Rot is removed, but $LX_NB was not grown because $why. The space stays unused; a partition tool (Windows: Disk Management, Extend Volume) can add it to $LX_NB later."
  s=$(lx_sect "$LX_NB")
  sectors=$((LX_NB_END + 1 - $(lx_field "$s" 3)))
  n=$(lx_partnum "$LX_NB")
  step "Giving the space back to $LX_NB"
  echo ",$sectors" | as_root sfdisk -q --no-reread --wipe-partitions never -N "$n" "/dev/$LX_RDISK" ||
    die "Could not extend $LX_NB; it is unchanged and the space stays unused."
  as_root partx -u --nr "$n" "/dev/$LX_RDISK" 2>/dev/null
  [ "$(as_root blockdev --getsize64 "/dev/$LX_NB" 2>/dev/null)" = $((sectors * $(lx_field "$s" 5))) ] ||
    die "$LX_NB is extended in the partition table, but this system still sees its old size. Restart, then grow its file system: $(lx_un_grow_hint)."
  case $LX_NB_FS in
    ntfs)
      printf 'y\n' | as_root ntfsresize --no-progress-bar "/dev/$LX_NB" >/dev/null ||
        die "ntfsresize could not grow $LX_NB; its partition is extended. To finish, $(lx_un_grow_hint)."
      ;;
    ext4)
      as_root e2fsck -f -p "/dev/$LX_NB" >/dev/null
      [ $? -le 1 ] || die "e2fsck found problems on $LX_NB. Check it with sudo e2fsck -f /dev/$LX_NB, then run $(lx_un_grow_hint)."
      as_root resize2fs "/dev/$LX_NB" >/dev/null 2>&1 || die "resize2fs could not grow $LX_NB. Run $(lx_un_grow_hint)."
      ;;
  esac
  done_ "$LX_NB has its space back."
}

lx_uninstall() {
  need_cmd lsblk sfdisk findmnt wipefs mount umount partx blockdev efibootmgr find cmp awk sed paste
  lx_root
  step "Looking for Rot on this PC (read only)"
  lx_detect
  [ "$LX_UEFI" = 1 ] ||
    die "This system started in legacy BIOS mode, so the firmware's boot entries cannot be changed. Start it (or a live USB) in UEFI mode and run the command again."
  ROT_CLEANUP=lx_unmount_all
  lx_un_find
  [ -z "$LX_ODD" ] || lx_un_refuse "$LX_ODD"
  if [ -z "$LX_RB" ]; then
    if [ -n "$LX_WHOLE" ]; then
      die "Rot is the only system on $(lx_list "$LX_WHOLE"), so this command leaves it alone. To replace Rot, install another system onto that disk; its installer erases Rot. If another disk holds the system you keep, erase this one with that system's disk tool (Windows: Disk Management)."
    fi
    say "No Rot installation was found on this PC's internal disks. Nothing was changed."
    exit 0
  fi
  for p in "$LX_RB" "$LX_RR"; do
    why=$(lx_in_use "$p")
    [ -n "$why" ] || continue
    [ "$(sed -n 's/^NAME=//p' "$ROT_ROOT/etc/os-release" 2>/dev/null | tr -d '"')" != Rot ] ||
      die "Rot cannot remove itself while it runs. Start the other system on this PC (or a live USB) and run the same command there."
    die "/dev/$p (Rot's) is in use: $why. Unmount or close it, then run the command again."
  done
  LX_ESPP=$(lx_recs P | grep "^P|$LX_RDISK|[^|]*|[^|]*|$LX_ESP|" | head -n 1 | cut -d'|' -f3)
  [ -n "$LX_ESPP" ] || lx_un_refuse "$LX_RDISK has Rot's partitions but no EFI system partition."
  lx_un_xboot
  lx_un_record
  LX_EM=$(lx_field "$(lx_part "$LX_ESPP")" 9) LX_ESP_OURS=
  if [ -z "$LX_EM" ]; then
    lx_mount "$LX_ESPP" ro || die "Could not read the EFI system partition /dev/$LX_ESPP."
    LX_EM=$LX_M LX_ESP_OURS=1
  fi
  lx_un_esp
  lx_un_firmware
  lx_un_neighbour
  lx_un_plan
  [ "$ROT_DRY_RUN" = 0 ] || exit 0
  tty_ready
  un_confirm lx_un_space_row
  lx_un_act
  if [ -n "$LX_NEXT" ]; then next=$(lx_field "$LX_NEXT" 5); else next=${LX_CREATE%%|*}; fi
  blank
  say "Restart the PC; it starts \"$next\"."
}

linux_main() {
  ROT_POWER=linux_power_source
  [ "$ROT_MAINTAIN" = 0 ] || die "--maintain is for Macs. On a PC, run 'rot-install' from the USB installer to repair Rot."
  [ "$ROT_UNINSTALL" = 0 ] || [ "$ROT_FORCE_USB" = 0 ] || die "--usb and --uninstall do not go together."
  case $(uname -m) in
    x86_64 | amd64) ;;
    aarch64 | arm64)
      if grep -qs apple "$ROT_ROOT/proc/device-tree/compatible"; then
        die "This is a Mac with Apple silicon. Run the same command in macOS."
      fi
      die "Rot for PCs needs an x86-64 processor; this one is $(uname -m)."
      ;;
    *) die "Rot for PCs needs an x86-64 processor; this one is $(uname -m)." ;;
  esac
  PATH=$PATH:/usr/sbin:/sbin
  if [ "$ROT_UNINSTALL" = 1 ]; then
    lx_uninstall
    return
  fi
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
