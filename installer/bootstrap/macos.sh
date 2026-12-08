# shellcheck shell=sh
# macOS on Apple silicon: Rot goes beside macOS through the Asahi Linux
# installer (pinned release, checked against its SHA-256), which is given
# Rot's installer data, so Rot is the only system it offers. The Rot
# package and its installer data are downloaded and checked first and the
# installer reads them from disk (REPO_BASE points at the download folder).

MAC_MIN_VERSION=13.5
MAC_ROT_MIN=$((30 * GB))
MAC_KEEP_FREE=$((60 * GB))
MAC_KEEP_FREE_MIN=$((40 * GB))

mac_power_source() {
  p=$(pmset -g batt 2>/dev/null | awk '
    /drawing from .AC Power/ { print "ac"; exit }
    /InternalBattery/ && match($0, /[0-9]+%/) { print "battery " substr($0, RSTART, RLENGTH - 1); exit }
  ')
  printf '%s\n' "${p:-none}"
}

mac_check_machine() {
  [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] ||
    die "This Mac has an Intel processor. Rot runs on Macs with Apple silicon (M1 and later)."
  [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" != 1 ] ||
    die "This Terminal runs in Intel mode (Rosetta). Quit Terminal, select it in Finder > Applications > Utilities, choose File > Get Info, turn off \"Open using Rosetta\", and run the command again."
  MAC_VERSION=$(sw_vers -productVersion 2>/dev/null)
  [ -n "$MAC_VERSION" ] || die "Could not read the macOS version."
  ver_ge "$MAC_VERSION" "$MAC_MIN_VERSION" ||
    die "Rot needs macOS $MAC_MIN_VERSION or later; this Mac has $MAC_VERSION. Update macOS in System Settings > General > Software Update, then run the command again."
  id -Gn 2>/dev/null | tr ' ' '\n' | grep -qx admin ||
    die "Log in to macOS as an administrator: setting up a second system needs an administrator's password."
  need_cmd curl diskutil tar plutil caffeinate sudo
}

# One record per line, '|'-separated:
#   D|disk|bytes            the internal disk
#   M|store|bytes|free|name the APFS container of the running macOS
#   O|text                  another system on the disk, left untouched
#   F|bytes                 a free area
mac_layout() {
  booted=$(diskutil info / 2>/dev/null | awk -F': *' '/APFS Physical Store/ { print $2; exit }')
  {
    diskutil apfs list 2>/dev/null | awk '
      function flush() {
        if (ref != "") printf "C|%s|%.0f|%.0f|%s\n", store, ceil, free, (sys != "" ? sys : first)
        ref = ""; store = ""; sys = ""; first = ""; ceil = 0; free = 0
      }
      /APFS Container Reference:/ { flush(); ref = $NF }
      /Size \(Capacity Ceiling\):/ { s = $0; sub(/.*Ceiling\): */, "", s); split(s, a, " "); ceil = a[1] }
      /Capacity Not Allocated:/ { s = $0; sub(/.*Allocated: */, "", s); split(s, a, " "); free = a[1] }
      /APFS Physical Store Disk:/ { store = $NF }
      /APFS Volume Disk \(Role\):/ { role = $NF }
      /^[| ]*Name:/ {
        n = $0; sub(/^[| ]*Name: */, "", n); sub(/ \(Case-(in)?sensitive\)$/, "", n)
        if (role == "(System)" && sys == "") sys = n
        if (first == "") first = n
      }
      END { flush() }
    '
    diskutil list internal physical 2>/dev/null | awk '
      /^\/dev\/disk[0-9]+ / { if (disk != "") exit; disk = $1; sub(/^\/dev\//, "", disk); next }
      disk == "" { next }
      /#: +TYPE +NAME/ { namecol = index($0, "NAME"); next }
      /^[ \t]*$/ { if (rows) exit; next }
      {
        rows++
        id = $NF; unit = $(NF - 1); num = $(NF - 2); sub(/^\*/, "", num)
        mult = unit == "TB" ? 1e12 : unit == "GB" ? 1e9 : unit == "MB" ? 1e6 : unit == "KB" ? 1e3 : 1
        bytes = num * mult
        if ($0 ~ /\(free space\)/) { printf "F|%.0f\n", bytes; next }
        if (!match($0, /^ *[0-9]+:/)) next
        type = substr($0, RLENGTH + 1, namecol - RLENGTH - 1); gsub(/^ +| +$/, "", type)
        name = substr($0, namecol); sub(/ +\*?[0-9.]+ [KMGT]?B +[^ ]+ *$/, "", name); gsub(/^ +| +$/, "", name)
        if (id == disk) printf "D|%s|%.0f\n", disk, bytes
        else printf "P|%s|%s|%s|%.0f\n", id, type, name, bytes
      }
    '
  } | awk -F'|' -v booted="$booted" '
    $1 == "C" { cceil[$2] = $3; cfree[$2] = $4; cname[$2] = $5; next }
    $1 == "D" || $1 == "F" { print; next }
    $1 == "P" {
      id = $2; type = $3
      if (type == "Apple_APFS_ISC" || type == "Apple_APFS_Recovery") { endgroup(); next }
      if (type == "Apple_APFS") {
        endgroup()
        if (id == booted || (booted == "" && !(seenmac++) && cceil[id] > 5e9)) {
          printf "M|%s|%.0f|%.0f|%s\n", id, cceil[id], cfree[id], cname[id]
        } else if (cceil[id] != "" && cceil[id] < 5e9) {
          group = cname[id]; parts = 0; linux = 0
        } else {
          printf "O|macOS volume \"%s\" (%s)\n", (cname[id] != "" ? cname[id] : id), id
        }
        next
      }
      if (group != "") { parts++; if (type != "EFI") linux++; next }
      printf "O|%s partition %s\n", type, id
    }
    function endgroup() {
      if (group != "") printf "O|%s (Linux, %s)\n", group, (parts ? parts " partitions" : "boot stub only")
      group = ""
    }
    END { endgroup() }
  '
}

mac_detect() {
  MAC_MODEL=$(system_profiler SPHardwareDataType 2>/dev/null | awk -F': ' '/Model Name/ { print $2; exit }')
  MAC_CHIP=$(sysctl -n machdep.cpu.brand_string 2>/dev/null)
  MAC_DISK='' MAC_DISK_SIZE='' MAC_STORE='' MAC_CEIL=0 MAC_FREE=0 MAC_NAME='' MAC_GAP=0 MAC_OTHERS=''
  layout=$(mac_layout)
  nl='
'
  oldifs=$IFS
  IFS=$nl
  for rec in $layout; do
    IFS='|'
    # shellcheck disable=SC2086
    set -- $rec
    IFS=$nl
    case $1 in
      D) MAC_DISK=$2 MAC_DISK_SIZE=$3 ;;
      M) MAC_STORE=$2 MAC_CEIL=$3 MAC_FREE=$4 MAC_NAME=$5 ;;
      O) MAC_OTHERS="$MAC_OTHERS$2$nl" ;;
      F) [ "$2" -le "$MAC_GAP" ] || MAC_GAP=$2 ;;
    esac
  done
  IFS=$oldifs
  [ -n "$MAC_DISK" ] || die "Could not find this Mac's internal disk (diskutil list internal physical)."
  [ -n "$MAC_STORE" ] && [ "$MAC_CEIL" -gt 0 ] ||
    die "Could not find the APFS container of the running macOS on $MAC_DISK."
  MAC_DOWNLOADS=$((ROT_APPLE_ZIP_SIZE + ROT_APPLE_DATA_SIZE + GB))
  MAC_USED=$((MAC_CEIL - MAC_FREE + MAC_DOWNLOADS))
}

round_up_gb() { echo $((($1 + GB - 1) / GB * GB)); }
round_down_gb() { echo $(($1 / GB * GB)); }

# Default: free space if there is enough; otherwise macOS keeps what it
# uses plus 60 GB (at least half the container) and Rot gets the rest,
# never leaving macOS less than 40 GB free.
mac_default_keep() {
  if [ "$MAC_GAP" -ge "$MAC_ROT_MIN" ]; then
    MAC_KEEP=
    return 0
  fi
  keep=$((MAC_USED + MAC_KEEP_FREE))
  [ "$keep" -ge $((MAC_CEIL / 2)) ] || keep=$((MAC_CEIL / 2))
  keep=$(round_up_gb "$keep")
  if [ $((MAC_CEIL - keep + MAC_GAP)) -lt "$MAC_ROT_MIN" ]; then
    keep=$(round_down_gb $((MAC_CEIL + MAC_GAP - MAC_ROT_MIN)))
  fi
  if [ "$keep" -lt $((MAC_USED + MAC_KEEP_FREE_MIN)) ]; then
    short=$((MAC_USED + MAC_KEEP_FREE_MIN + MAC_ROT_MIN - MAC_CEIL - MAC_GAP))
    die "Rot needs $(human "$MAC_ROT_MIN") and macOS must keep $(human "$MAC_KEEP_FREE_MIN") free. Free up about $(human "$short") in macOS (System Settings > General > Storage; old Time Machine snapshots count too), then run the command again."
  fi
  MAC_KEEP=$keep
}

mac_keep_valid() {
  lo=$(round_up_gb $((MAC_USED + MAC_KEEP_FREE_MIN)))
  hi=$(round_down_gb $((MAC_CEIL + MAC_GAP - MAC_ROT_MIN)))
  if [ "$1" -lt "$lo" ] || [ "$1" -gt "$hi" ]; then
    if [ "$lo" -gt "$hi" ]; then
      warn "macOS cannot be made smaller here without leaving it too little room."
    else
      warn "Choose a size from $(human "$lo") (macOS keeps $(human "$MAC_KEEP_FREE_MIN") free) to $(human "$hi") (Rot gets $(human "$MAC_ROT_MIN"))."
    fi
    return 1
  fi
}

mac_space_rows() {
  if [ -z "$MAC_KEEP" ]; then
    plan_row "Rot gets" "$(human "$MAC_GAP") of free space; macOS is not resized" "$1" \
      "Type a size for macOS below to make more room."
  else
    plan_row "Rot gets" "$(human $((MAC_CEIL - MAC_KEEP + MAC_GAP))), macOS keeps $(human "$MAC_KEEP")" "$1" \
      "macOS keeps $(human $((MAC_KEEP - MAC_USED + MAC_DOWNLOADS))) free. Type another size for macOS below to change this."
  fi
}

mac_plan() {
  plan_title "Rot $ROT_VERSION for this Mac"
  plan_row Mac "${MAC_MODEL:-Mac}${MAC_CHIP:+, $MAC_CHIP}, macOS $MAC_VERSION" detected
  plan_row Disk "$MAC_DISK, $(human "$MAC_DISK_SIZE")" detected
  plan_row macOS "\"$MAC_NAME\", $(human "$MAC_CEIL"), $(human "$MAC_FREE") free" detected
  if [ -n "$MAC_OTHERS" ]; then
    printf '%s' "$MAC_OTHERS" | while IFS= read -r o; do
      plan_row Also "$o, left untouched" detected
    done
  fi
  mac_space_rows default
  plan_row Download "Rot $(human "$ROT_APPLE_ZIP_SIZE") and the Asahi Linux installer $ASAHI_INSTALLER_VERSION" "" \
    "Each file is checked against its SHA-256 before use."
  plan_row Boot "Hold the power button at startup to choose macOS or Rot" "" \
    "macOS stays as it is. Rot starts by default after installation."
  plan_end
}

mac_answers() {
  say "${C_BOLD}Next${C_RESET}: the Asahi Linux installer, which sets up the partitions and"
  say "booting, asks a few questions. Answer them like this:"
  blank
  say "  ${C_DIM}Press Enter to continue${C_RESET}   Enter"
  if [ -n "$MAC_KEEP" ]; then
    say "  ${C_DIM}Action${C_RESET}                    r   ${C_DIM}(make room by resizing macOS)${C_RESET}"
    say "  ${C_DIM}New size${C_RESET}                  $((MAC_KEEP / GB))GB, then y"
  fi
  say "  ${C_DIM}Action${C_RESET}                    f   ${C_DIM}(install into free space)${C_RESET}"
  say "  ${C_DIM}OS${C_RESET}                        1   ${C_DIM}(Rot, the only choice)${C_RESET}"
  say "  ${C_DIM}New OS size, OS name${C_RESET}      Enter, Enter   ${C_DIM}(all of the free space, \"Rot\")${C_RESET}"
  blank
  say "Then enter your macOS password and follow its steps to restart. Rot's"
  say "first start asks for your name, a password and how Rot should look."
  blank
}

mac_ask() {
  while :; do
    ask "Press Enter to download and start, type a size for macOS (such as 300GB), or q to quit:"
    case $ROT_ANSWER in
      '') return 0 ;;
      q | Q) say "Quit. Nothing was changed."; exit 0 ;;
    esac
    keep=$(parse_size "$ROT_ANSWER")
    if [ -z "$keep" ]; then
      warn "\"$ROT_ANSWER\" is not a size. Type a number of gigabytes, such as 300GB."
      continue
    fi
    keep=$(round_down_gb "$keep")
    mac_keep_valid "$keep" || continue
    MAC_KEEP=$keep
    blank
    mac_space_rows chosen
    blank
    mac_answers
  done
}

mac_check_data() {
  pkg=$(plutil -extract os_list.0.package raw -o - "$1" 2>/dev/null)
  [ "$pkg" = "$ROT_APPLE_ZIP" ] ||
    die "The installer data offers \"$pkg\", not this release's $ROT_APPLE_ZIP."
  ! plutil -extract os_list.1 xml1 -o /dev/null "$1" 2>/dev/null ||
    die "The installer data lists more than one system; it must offer Rot only."
}

# mac_run_installer WITH_PACKAGE: downloads and checks the Asahi Linux
# installer, Rot's installer data and (for an installation) Rot's package,
# then runs the installer with them.
mac_run_installer() {
  check_power
  base=${ROT_DOWNLOAD_DIR:-${TMPDIR:-/tmp}}
  work_dir "${base%/}/rot-install-$ROT_VERSION"
  need_space "$ROT_WORK" "$MAC_DOWNLOADS"
  tarball=$ROT_WORK/asahi-installer-$ASAHI_INSTALLER_VERSION.tar.gz
  fetch_verified "$ASAHI_INSTALLER_URL" "$ASAHI_INSTALLER_SHA256" "$tarball"
  fetch_verified "$ROT_SITE/$ROT_APPLE_DATA" "$ROT_APPLE_DATA_SHA256" "$ROT_WORK/installer_data.json" "$ROT_APPLE_DATA_SIZE"
  if [ "$1" = 1 ]; then
    mkdir -p "$ROT_WORK/os"
    fetch_verified "$ROT_SITE/$ROT_APPLE_ZIP" "$ROT_APPLE_ZIP_SHA256" "$ROT_WORK/os/$ROT_APPLE_ZIP" "$ROT_APPLE_ZIP_SIZE"
  fi
  mac_check_data "$ROT_WORK/installer_data.json"

  inst=$ROT_WORK/asahi-installer
  rm -rf "$inst" 2>/dev/null || sudo rm -rf "$inst"
  if ! mkdir "$inst" || ! tar -xzf "$tarball" -C "$inst"; then
    die "Could not unpack the Asahi Linux installer."
  fi
  [ -f "$inst/install.sh" ] || die "The Asahi Linux installer package has no install.sh."
  cp "$ROT_WORK/installer_data.json" "$inst/installer_data.json"

  step "Starting the Asahi Linux installer (it asks for your macOS password)"
  ROT_CHANGED=1
  (cd "$inst" && caffeinate -dis sudo env DISTRO=Rot DISTRO_DOCS="$ROT_SITE" REPO_BASE="$ROT_WORK" /bin/sh ./install.sh)
  status=$?
  rm -f "$ROT_WORK/os/$ROT_APPLE_ZIP" "$tarball"
  [ "$status" -eq 0 ] ||
    die "The Asahi Linux installer stopped (status $status); its messages above say how far it got. Its log is $inst/installer.log."
  ROT_WORK_DONE=1
  done_ "The Asahi Linux installer has finished."
}

# For an existing Rot: the Asahi Linux installer's own maintenance options
# (repair an interrupted installation, upgrade m1n1, rebuild the firmware
# package after a macOS update). Rot's package is not downloaded.
mac_maintain() {
  MAC_DOWNLOADS=$((ROT_APPLE_DATA_SIZE + GB))
  plan_title "Rot $ROT_VERSION: Asahi Linux installer tools"
  plan_row Repair "p   finish an interrupted installation"
  plan_row Firmware "v   rebuild the firmware package after a macOS update"
  plan_row m1n1 "m   upgrade m1n1, when Rot's release notes say so"
  plan_end
  [ "$ROT_DRY_RUN" = 0 ] || exit 0
  tty_ready
  ask "Press Enter to download and start the Asahi Linux installer, or q to quit:"
  case $ROT_ANSWER in
    q | Q) say "Quit. Nothing was changed."; exit 0 ;;
  esac
  mac_run_installer 0
}

mac_main() {
  ROT_POWER=mac_power_source
  [ "$ROT_FORCE_USB" = 0 ] || die "--usb is for PCs. On a Mac, Rot installs beside macOS."
  mac_check_machine
  if [ "$ROT_MAINTAIN" = 1 ]; then
    mac_maintain
    return
  fi
  step "Looking at this Mac (read only)"
  mac_detect
  mac_default_keep
  mac_plan
  mac_answers
  [ "$ROT_DRY_RUN" = 0 ] || exit 0
  tty_ready
  mac_ask
  mac_run_installer 1
}
