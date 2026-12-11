# shellcheck shell=sh
# Shared by every platform part of the Rot bootstrap: output, the plan,
# the one question, verified downloads and the checks made before anything
# changes. Release values (ROT_VERSION, ROT_SITE, file names, their URLs,
# SHA-256 values and sizes) are set by the header that default.nix writes
# above this file.

ROT_CHANGED=0
ROT_DRY_RUN=0
ROT_FORCE_USB=0
ROT_MAINTAIN=0
ROT_UNINSTALL=0
ROT_CLEANUP=
ROT_WORK=
ROT_WORK_DONE=0
ROT_ROOT=${ROT_TEST_ROOT:-}

ROT_NL='
'
GB=1000000000
GIB=1073741824
MIB=1048576

ui_init() {
  if [ -t 1 ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-dumb}" != dumb ]; then
    esc=$(printf '\033')
    C_RESET="${esc}[0m" C_BOLD="${esc}[1m" C_DIM="${esc}[2m"
    C_RED="${esc}[31m" C_GREEN="${esc}[32m" C_YELLOW="${esc}[33m" C_CYAN="${esc}[36m"
    C_ACCENT="${esc}[38;5;209m"
  else
    C_RESET='' C_BOLD='' C_DIM='' C_RED='' C_GREEN='' C_YELLOW='' C_CYAN='' C_ACCENT=''
  fi
}

say() { printf '%s\n' "$*"; }
blank() { printf '\n'; }
step() { printf '%s›%s %s\n' "$C_ACCENT" "$C_RESET" "$*"; }
done_() { printf '%s✓%s %s\n' "$C_GREEN" "$C_RESET" "$*"; }
warn() { printf '%s!%s %s\n' "$C_YELLOW" "$C_RESET" "$*" >&2; }

die() {
  printf '\n%sStopped.%s %s\n' "$C_RED$C_BOLD" "$C_RESET" "$*" >&2
  if [ "$ROT_CHANGED" = 0 ]; then
    printf '%sNothing on this computer was changed.%s\n' "$C_DIM" "$C_RESET" >&2
  fi
  exit 1
}

need_cmd() {
  for c in "$@"; do
    command -v "$c" >/dev/null 2>&1 || die "This needs the program '$c', which is not installed here."
  done
}

# The plan: one row per decision, tagged with where its value comes from,
# with an optional one-line explanation under it.
plan_title() {
  blank
  printf '  %s%s%s\n\n' "$C_BOLD" "$*" "$C_RESET"
}

plan_row() {
  case ${3:-} in
    detected) tag=" $C_CYAN· detected$C_RESET" ;;
    default) tag=" $C_GREEN· default$C_RESET" ;;
    chosen) tag=" $C_YELLOW· your choice$C_RESET" ;;
    *) tag= ;;
  esac
  printf '  %s%-10s%s %s%s\n' "$C_DIM" "$1" "$C_RESET" "$2" "$tag"
  [ -z "${4:-}" ] || plan_note "$4"
}

plan_note() { printf '  %-10s %s%s%s\n' "" "$C_DIM" "$*" "$C_RESET"; }

plan_end() { blank; }

tty_ready() {
  (: </dev/tty) 2>/dev/null || die "Run this in a terminal window: it asks you one question before it starts."
}

# Reads one answer from the terminal, also when the script itself arrives
# through a pipe (curl ... | sh).
ask() {
  printf '%s%s%s ' "$C_BOLD" "$*" "$C_RESET"
  IFS= read -r ROT_ANSWER </dev/tty || die "No answer was given."
  ROT_ANSWER=$(printf '%s' "$ROT_ANSWER" | tr -d '[:space:]')
}

human() {
  awk -v b="$1" 'BEGIN {
    if (b >= 1e12) printf "%.1f TB", b / 1e12
    else if (b >= 1e9) printf "%.1f GB", b / 1e9
    else if (b >= 1e6) printf "%.0f MB", b / 1e6
    else printf "%.0f KB", b / 1e3
  }'
}

# "250", "250GB", "250 gb", "1.5TB" -> bytes (powers of ten, as macOS
# and the Asahi installer count). Prints nothing for anything else.
parse_size() {
  printf '%s' "$1" | tr '[:lower:]' '[:upper:]' | awk '{
    if (match($0, /^[0-9]+(\.[0-9]+)?/)) {
      n = substr($0, 1, RLENGTH); u = substr($0, RLENGTH + 1)
      if (u == "" || u == "G" || u == "GB") printf "%.0f", n * 1e9
      else if (u == "T" || u == "TB") printf "%.0f", n * 1e12
    }
  }'
}

ver_ge() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    na = split(a, x, "."); nb = split(b, y, ".")
    for (i = 1; i <= (na > nb ? na : nb); i++) {
      if (x[i] + 0 > y[i] + 0) exit 0
      if (x[i] + 0 < y[i] + 0) exit 1
    }
    exit 0
  }'
}

file_size() { wc -c <"$1" | tr -d ' '; }

sha256_stream() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum | awk '{ print $1 }'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 | awk '{ print $1 }'
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 -r | awk '{ print $1 }'
  else
    die "No SHA-256 tool (sha256sum, shasum or openssl) is installed, so downloads cannot be checked."
  fi
}

sha256_of() { sha256_stream <"$1"; }

free_bytes() {
  df -Pk "$1" 2>/dev/null | awk 'NR == 2 { printf "%.0f", $4 * 1024 }'
}

need_space() {
  have=$(free_bytes "$1")
  [ -n "$have" ] || die "Could not read the free space in $1."
  [ "$have" -ge "$2" ] || die "Downloading needs $(human "$2") free in $1, which has $(human "$have"). Free up some space, or set ROT_DOWNLOAD_DIR to a folder with more room."
}

# Power must not fail during a resize or a write: on AC, or a battery
# above half. $ROT_POWER (set per platform) prints "ac", "battery <percent>"
# or "none".
check_power() {
  while :; do
    p_state=$($ROT_POWER)
    p_pct=${p_state#battery }
    case $p_state in
      ac | none) return 0 ;;
      battery\ [0-9]*) [ "$p_pct" -gt 50 ] && return 0 ;;
      *) return 0 ;;
    esac
    warn "The battery is at $p_pct%. Plug in the power adapter so nothing is interrupted."
    ask "Press Enter when it is plugged in, or type q to quit:"
    [ "$ROT_ANSWER" != q ] || { say "Quit. Nothing was changed."; exit 0; }
  done
}

# The one question before Rot is removed. When the system before Rot can
# take the freed space (UN_CAN_GROW=1, named by UN_TO), g gives it the
# space and k leaves it unused; either redraws the plan's space row with $1.
un_confirm() {
  while :; do
    if [ "$UN_CAN_GROW" = 0 ]; then
      un_q="Type yes to remove Rot, or q to quit:"
    elif [ "$UN_GROW" = 1 ]; then
      un_q="Type yes to remove Rot and grow $UN_TO, k to leave the space unused instead, or q to quit:"
    else
      un_q="Type yes to remove Rot, g to also give its space to $UN_TO, or q to quit:"
    fi
    ask "$un_q"
    case $UN_CAN_GROW$UN_GROW$ROT_ANSWER in
      ??yes | ??YES | ??Yes) return 0 ;;
      ??q | ??Q) say "Quit. Nothing was changed."; exit 0 ;;
      11k | 11K | 10g | 10G)
        UN_GROW=$((1 - UN_GROW))
        blank
        $1 chosen
        blank
        continue
        ;;
    esac
    warn "$un_q"
  done
}

# A private download folder per release: a second run resumes or reuses
# verified files. Removed after success, kept after a failure.
work_dir() {
  ROT_WORK=$1
  if [ -L "$ROT_WORK" ] || { [ -e "$ROT_WORK" ] && [ -z "$(find "$ROT_WORK" -prune -user "$(id -u)")" ]; }; then
    die "$ROT_WORK exists but does not belong to you. Remove it, or set ROT_DOWNLOAD_DIR to another folder."
  fi
  (umask 077 && mkdir -p "$ROT_WORK") || die "Could not create $ROT_WORK."
}

# fetch_verified URL SHA256 DEST [SIZE]: https only, retried and resumed;
# DEST appears only once its SHA-256 matches the value built into this
# script.
fetch_verified() {
  f_url=$1 f_want=$2 f_dest=$3 f_size=${4:-}
  f_name=${f_dest##*/}
  if [ -f "$f_dest" ] && [ "$(sha256_of "$f_dest")" = "$f_want" ]; then
    done_ "$f_name (already downloaded and checked)"
    return 0
  fi
  f_part=$f_dest.part
  if [ -n "$f_size" ] && [ -f "$f_part" ] && [ "$(file_size "$f_part")" -gt "$f_size" ]; then
    rm -f "$f_part"
  fi
  step "Downloading $f_name${f_size:+ ($(human "$f_size"))}"
  f_try=1
  while :; do
    if [ -n "$f_size" ] && [ -f "$f_part" ] && [ "$(file_size "$f_part")" -eq "$f_size" ]; then
      break
    fi
    if [ -t 2 ]; then f_progress=--progress-bar; else f_progress=--silent; fi
    curl --fail --location --proto '=https' --tlsv1.2 --show-error "$f_progress" \
      --retry 3 --retry-delay 2 --connect-timeout 20 \
      --continue-at - --output "$f_part" "$f_url"
    case $? in
      0) break ;;
      33) rm -f "$f_part" ;;
    esac
    [ -f "$f_part" ] && [ "$(sha256_of "$f_part")" = "$f_want" ] && break
    [ "$f_try" -lt 4 ] || die "Could not download $f_url. Check the network and run the command again; it resumes where it stopped."
    f_try=$((f_try + 1))
    warn "The download was interrupted; resuming (attempt $f_try of 4)."
    sleep 3
  done
  f_got=$(sha256_of "$f_part")
  if [ "$f_got" != "$f_want" ]; then
    rm -f "$f_part"
    die "$f_name does not match the SHA-256 published with this release (expected $f_want, got $f_got). The file was deleted. Run the command again; if this repeats, the download is being altered on its way."
  fi
  mv "$f_part" "$f_dest"
  done_ "$f_name matches its SHA-256"
}

rot_exit() {
  status=$?
  [ -z "$ROT_CLEANUP" ] || $ROT_CLEANUP
  if [ "$status" -ne 0 ] && [ -n "$ROT_WORK" ] && [ -d "$ROT_WORK" ] && [ "$ROT_WORK_DONE" = 0 ]; then
    printf '%sDownloads are kept in %s, so running the command again resumes. Delete that folder to free the space.%s\n' "$C_DIM" "$ROT_WORK" "$C_RESET" >&2
  fi
  exit "$status"
}

rot_traps() {
  trap rot_exit EXIT
  trap 'exit 130' INT TERM HUP
}

work_finished() {
  ROT_WORK_DONE=1
  [ -z "$ROT_WORK" ] || rm -rf "$ROT_WORK"
}
