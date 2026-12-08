# rot-foreign-sync: reconcile the user's Rot-managed Distrobox container for
# one distribution with the package list in /etc/rot/foreign/<distro>.json.
# Body of a writeShellApplication (bash with errexit, nounset, pipefail);
# see modules/groups/foreign-packages.nix and docs/foreign-packages.md.
#
#   rot-foreign-sync [--quiet] <distro>   synchronise (run as the user)
#   rot-foreign-sync --create <distro>    synchronise, and create and set up
#                                         the container even when no package
#                                         is declared (for `rot pkg search`)
#   rot-foreign-sync --purge <distro>     delete the container, its exports
#                                         and the state for this user
#
# Everything distribution-specific comes from /etc/rot/foreign/distros.json.
# The container is `rot-<distro>`; state is
# $XDG_STATE_HOME/rot/foreign/<distro>.json, written atomically. Rot only
# removes packages it installed itself (`managed`). --quiet is the
# background mode of rot-foreign@<distro>.service: it also returns at once
# when nothing changed since the last successful run, so login never pays
# for a container start. A foreground run always reconciles fully.

export LC_ALL=C
export DBX_CONTAINER_MANAGER=podman
export DBX_NON_INTERACTIVE=1

readonly prog=rot-foreign-sync
readonly etc_dir=/etc/rot/foreign
readonly distros_json=$etc_dir/distros.json
# Distrobox is always run through the system profile, never a store path:
# it records its own location in each container (entrypoint and
# distrobox-export mounts) and in every exported launcher, and those must
# keep working after Distrobox is updated and old store paths are collected.
readonly sw_bin=/run/current-system/sw/bin
readonly distrobox=$sw_bin/distrobox
readonly name_re='^[A-Za-z0-9@_+][A-Za-z0-9@._+-]*$'

quiet=0
purge=0
create=0
distro=

usage() {
  printf 'usage: %s [--quiet] [--create] <distro>\n       %s --purge <distro>\n' "$prog" "$prog"
}

die() {
  printf '%s: %s\n' "$prog" "$*" >&2
  exit 1
}

while [ $# -gt 0 ]; do
  case $1 in
    --quiet) quiet=1 ;;
    --purge) purge=1 ;;
    --create) create=1 ;;
    -h | --help)
      usage
      exit 0
      ;;
    -*)
      usage >&2
      exit 2
      ;;
    *)
      if [ -n "$distro" ]; then
        usage >&2
        exit 2
      fi
      distro=$1
      ;;
  esac
  shift
done

if [ -z "$distro" ]; then
  usage >&2
  exit 2
fi
[[ $distro =~ ^[a-z0-9][a-z0-9-]*$ ]] || die "invalid distribution name '$distro'"

info() {
  if [ "$quiet" -eq 0 ]; then
    printf '%s: %s: %s\n' "$prog" "$distro" "$*" >&2
  fi
}

# ---------------------------------------------------------------------------
# Preconditions

[ "$(id -u)" -ne 0 ] || die "run this as your user, not as root"
[ -n "${HOME:-}" ] || die "HOME is not set"
if [ -z "${XDG_RUNTIME_DIR:-}" ] || [ ! -d "$XDG_RUNTIME_DIR" ]; then
  die "XDG_RUNTIME_DIR is not set; run this from your own login session (not through sudo or su)"
fi
[ -r "$distros_json" ] ||
  die "$distros_json is missing; enable the group with 'rot group enable foreign-packages --now'"
jq -e --arg d "$distro" 'has($d)' "$distros_json" >/dev/null ||
  die "unknown distribution '$distro' on this system (available: $(jq -r 'keys | join(", ")' "$distros_json"))"
[ -x "$distrobox" ] || die "$distrobox is missing; apply the configuration with the foreign-packages group enabled"

user=$(id -un)
container=rot-$distro
dname=$(jq -r --arg d "$distro" '.[$d].name' "$distros_json")
image=$(jq -r --arg d "$distro" '.[$d].image' "$distros_json")
apps_dir=$HOME/.local/share/applications
bin_dir=$HOME/.local/bin
state_dir=${XDG_STATE_HOME:-$HOME/.local/state}/rot/foreign
state_file=$state_dir/$distro.json
desired_file=$etc_dir/$distro.json

# Desired packages for this user. A missing file means the distribution is
# not configured (any more): packages Rot installed earlier are removed.
desired=
if [ -e "$desired_file" ]; then
  jq -e 'type == "object"' "$desired_file" >/dev/null 2>&1 || die "$desired_file is not valid JSON"
  if jq -e --arg u "$user" '(.users // []) | index($u) != null' "$desired_file" >/dev/null; then
    desired=$(jq -r '(.packages // [])[]' "$desired_file" | sort -u)
  elif [ "$create" -eq 0 ]; then
    info "$user is not in the users list of $desired_file; nothing to do"
    exit 0
  fi
  while IFS= read -r p; do
    [ -z "$p" ] || [[ $p =~ $name_re ]] || die "invalid package name '$p' in $desired_file"
  done <<<"$desired"
elif [ ! -e "$state_file" ] && [ "$create" -eq 0 ]; then
  info "not configured; nothing to do"
  exit 0
fi

# ---------------------------------------------------------------------------
# Helpers on newline-separated, sorted, unique lists

lines() { printf '%s\n' "$1" | sed '/^$/d' | sort -u; }
minus() { comm -23 <(lines "$1") <(lines "$2"); }
both() { comm -12 <(lines "$1") <(lines "$2"); }
lines_json() { lines "$1" | jq -Rnc '[inputs]'; }

# argv of a command from distros.json into the array `cmd`.
cmd=()
load_cmd() {
  cmd=()
  mapfile -d '' -t cmd < <(jq --raw-output0 --arg d "$distro" --arg k "$1" '.[$d].commands[$k] // [] | .[]' "$distros_json")
  [ "${#cmd[@]}" -gt 0 ] || fail "$distros_json has no '$1' command for $distro"
}

# Run a command inside the container, never interactive. The lock
# descriptor is closed so that container processes started on the way
# (conmon, the container's init) never hold the lock.
in_box() {
  "$distrobox" enter --name "$container" --no-tty --no-workdir -- "$@" </dev/null 9>&-
}

# ---------------------------------------------------------------------------
# Lock and state

mkdir -p "$state_dir"
exec 9>"$XDG_RUNTIME_DIR/rot-foreign-$distro.lock"
if ! flock -n 9; then
  info "waiting for another synchronisation of $distro to finish"
  flock 9
fi

state='{}'
if [ -e "$state_file" ]; then
  if jq -e 'type == "object"' "$state_file" >/dev/null 2>&1; then
    state=$(<"$state_file")
  else
    printf '%s: %s: ignoring unreadable state file %s\n' "$prog" "$distro" "$state_file" >&2
  fi
fi
st() { jq -r "$1" <<<"$state"; }
prev_container=$(st '.container // ""')
prev_ok=$(st '.ok // false')
prev_desired=$(lines "$(st '(.desired // [])[]')")
last_sync=$(st '.lastSync // 0')
managed=$(lines "$(st '(.managed // [])[]')")
exports=$(jq -c '.exports // {}' <<<"$state")
cid=$prev_container
bootstrapped=$(st '.bootstrapped // ""')

# exports: { "<package>": { "apps": [container paths], "bins": [container paths] } }
# exported (interface view): the host files those entries created.
write_state() {
  local ok=$1 err=$2 tmp
  tmp=$(mktemp "$state_dir/.$distro.json.XXXXXX")
  if jq -n \
    --argjson managed "$(lines_json "$managed")" \
    --argjson desired "$(lines_json "$desired")" \
    --argjson exports "$exports" \
    --arg container "$cid" \
    --arg bootstrapped "$bootstrapped" \
    --arg image "$image" \
    --argjson ok "$ok" \
    --arg error "$err" \
    --argjson lastSync "$last_sync" \
    --arg appsDir "$apps_dir" \
    --arg binDir "$bin_dir" \
    --arg box "$container" \
    '{
      managed: $managed,
      exported: {
        apps: ([$exports[] | .apps[] | "\($appsDir)/\($box)-\(split("/") | last)"] | unique),
        bins: ([$exports[] | .bins[] | "\($binDir)/\(split("/") | last)"] | unique)
      },
      lastSync: $lastSync,
      ok: $ok,
      error: $error,
      container: $container,
      image: $image,
      bootstrapped: $bootstrapped,
      desired: $desired,
      exports: $exports
    }' >"$tmp"; then
    mv -f "$tmp" "$state_file"
  else
    rm -f "$tmp"
    printf '%s: %s: could not write %s\n' "$prog" "$distro" "$state_file" >&2
  fi
}

state_ready=0
finished=0
fail() {
  finished=1
  if [ "$state_ready" -eq 1 ]; then
    write_state false "$*"
  fi
  printf '%s: %s: %s\n' "$prog" "$distro" "$*" >&2
  exit 1
}
on_exit() {
  local rc=$?
  if [ "$rc" -ne 0 ] && [ "$finished" -eq 0 ] && [ "$state_ready" -eq 1 ]; then
    write_state false "synchronisation stopped unexpectedly (status $rc); run 'rot pkg sync $distro' to see the details"
  fi
}
trap on_exit EXIT
trap 'exit 143' TERM INT HUP

# Sets `cid` to the container's ID, or empty when it does not exist.
inspect_container() {
  local rc=0
  podman container exists "$container" 9>&- || rc=$?
  case $rc in
    0) cid=$(podman container inspect --format '{{.Id}}' "$container" 9>&-) ;;
    1) cid= ;;
    *) fail "podman is not usable (podman container exists exited with status $rc); 'podman info' shows why" ;;
  esac
}

# ---------------------------------------------------------------------------
# Exports

host_app() { printf '%s/%s-%s' "$apps_dir" "$container" "${1##*/}"; }
host_bin() { printf '%s/%s' "$bin_dir" "${1##*/}"; }

# True when a file in ~/.local/bin is a launcher exported from our container.
ours() {
  [ -f "$1" ] && grep -q '^# distrobox_binary' "$1" && grep -qx "# name: $container" "$1"
}

remove_host_entries() { # <json {apps, bins}>
  local entry
  while IFS= read -r entry; do
    [ -n "$entry" ] && rm -f "$(host_app "$entry")"
  done < <(jq -r '.apps[]?' <<<"$1")
  while IFS= read -r entry; do
    if [ -n "$entry" ] && ours "$(host_bin "$entry")"; then
      rm -f "$(host_bin "$entry")"
    fi
  done < <(jq -r '.bins[]?' <<<"$1")
}

# Removes a package's exports. While the package is still installed, apps
# are unexported inside the container so their copied icons go too.
unexport_pkg() { # <package> <still installed: 0|1>
  local pkg=$1 installed_now=$2 entry apps=()
  entry=$(jq -c --arg p "$pkg" '.[$p] // {apps: [], bins: []}' <<<"$exports")
  if [ "$installed_now" -eq 1 ] && [ -n "$cid" ]; then
    mapfile -t apps < <(jq -r '.apps[]' <<<"$entry")
    if [ "${#apps[@]}" -gt 0 ]; then
      # shellcheck disable=SC2016 # expanded by the container's shell
      in_box sh -c 'for f do distrobox-export --app "$f" --delete >/dev/null 2>&1 || true; done' sh "${apps[@]}" >/dev/null || true
    fi
  fi
  remove_host_entries "$entry"
  exports=$(jq -c --arg p "$pkg" 'del(.[$p])' <<<"$exports")
}

# Runs distrobox-export for each item inside the container; prints the
# items that were exported.
run_exports() { # <app|bin> <items...>
  local kind=$1 out
  shift
  [ $# -gt 0 ] || return 0
  if [ "$kind" = app ]; then
    # shellcheck disable=SC2016 # expanded by the container's shell
    out=$(in_box sh -c 'label=$1; shift; for f do if distrobox-export --app "$f" --export-label "$label" >/dev/null 2>&1; then echo "rot-export-ok $f"; fi; done' sh "($dname)" "$@") || true
  else
    # shellcheck disable=SC2016 # expanded by the container's shell
    out=$(in_box sh -c 'dir=$1; shift; for b do if distrobox-export --bin "$b" --export-path "$dir" >/dev/null 2>&1; then echo "rot-export-ok $b"; fi; done' sh "$bin_dir" "$@") || true
  fi
  printf '%s\n' "$out" | sed -n 's/^rot-export-ok //p'
}

# distrobox-export adds StartupWMClass=<path> when the entry has none, which
# no window matches; use the desktop file ID, the usual application ID.
fix_wm_class() { # <container desktop path>
  local f id
  f=$(host_app "$1")
  id=${1##*/}
  id=${id%.desktop}
  if [ -f "$f" ] && [[ $id =~ ^[A-Za-z0-9._-]+$ ]] && grep -q '^StartupWMClass=/' "$f"; then
    sed -i "s|^StartupWMClass=/.*|StartupWMClass=$id|" "$f"
  fi
}

errors=()
note_error() {
  errors+=("$*")
  printf '%s: %s: %s\n' "$prog" "$distro" "$*" >&2
}

# Lists a package's files, exports its desktop entries and commands, and
# records what was exported. Commands the host already provides, and files
# in ~/.local/bin that are not our launchers, are left alone.
export_pkg() { # <package>
  local pkg=$1 files f b want_apps=() want_bins=() done_apps done_bins old
  load_cmd listFiles
  if ! files=$(in_box "${cmd[@]}" "$pkg"); then
    note_error "could not list the files of $pkg"
    return 0
  fi
  mapfile -t want_apps < <(printf '%s\n' "$files" | grep -E '^/usr/share/applications/[^/[:space:]]+\.desktop$' | sort -u || true)
  while IFS= read -r f; do
    [ -n "$f" ] || continue
    b=${f##*/}
    if [ -e "$sw_bin/$b" ] || [ -e "/run/wrappers/bin/$b" ]; then
      info "not exporting $b from $pkg: the host already provides it"
      continue
    fi
    if [ -e "$bin_dir/$b" ] && ! ours "$bin_dir/$b"; then
      info "not exporting $b from $pkg: $bin_dir/$b exists and is not a $container launcher"
      continue
    fi
    want_bins+=("$f")
  done < <(printf '%s\n' "$files" | grep -E '^/(usr/)?bin/[^/[:space:]]+$' |
    awk -F/ '{ print $NF "\t" $0 }' | sort -t "$(printf '\t')" -k1,1 -k2,2r |
    awk -F '\t' '!seen[$1]++ { print $2 }' || true)

  done_apps=$(run_exports app "${want_apps[@]}")
  done_bins=$(run_exports bin "${want_bins[@]}")
  while IFS= read -r f; do
    [ -n "$f" ] && fix_wm_class "$f"
  done <<<"$done_apps"

  # Entries this package exported before but no longer ships.
  old=$(jq -c --arg p "$pkg" '.[$p] // {apps: [], bins: []}' <<<"$exports")
  remove_host_entries "$(jq -c \
    --argjson apps "$(lines_json "$done_apps")" --argjson bins "$(lines_json "$done_bins")" \
    '{apps: (.apps - $apps), bins: (.bins - $bins)}' <<<"$old")"

  exports=$(jq -c --arg p "$pkg" \
    --argjson apps "$(lines_json "$done_apps")" --argjson bins "$(lines_json "$done_bins")" \
    '.[$p] = {apps: $apps, bins: $bins}' <<<"$exports")

  if [ "$(lines "$done_apps" | wc -l)" -ne "${#want_apps[@]}" ] ||
    [ "$(lines "$done_bins" | wc -l)" -ne "${#want_bins[@]}" ]; then
    note_error "some desktop entries or commands of $pkg could not be exported"
  fi
}

# True when every host file recorded for the package exists.
exports_present() { # <package>
  local f
  while IFS= read -r f; do
    [ -z "$f" ] || [ -e "$(host_app "$f")" ] || return 1
  done < <(jq -r --arg p "$1" '.[$p].apps[]?' <<<"$exports")
  while IFS= read -r f; do
    [ -z "$f" ] || ours "$(host_bin "$f")" || return 1
  done < <(jq -r --arg p "$1" '.[$p].bins[]?' <<<"$exports")
}

all_exports_present() {
  local pkg
  while IFS= read -r pkg; do
    [ -z "$pkg" ] || exports_present "$pkg" || return 1
  done < <(jq -r 'keys[]' <<<"$exports")
}

installed=
refresh_installed() {
  local out
  load_cmd listExplicit
  out=$(in_box "${cmd[@]}") || fail "could not list the installed packages in $container"
  installed=$(lines "$(printf '%s\n' "$out" | sed 's/[[:space:]]*$//')")
}

# ---------------------------------------------------------------------------
# --purge

if [ "$purge" -eq 1 ]; then
  inspect_container
  if [ -n "$cid" ]; then
    info "removing container $container and its exported launchers"
    "$distrobox" rm --force "$container" </dev/null 9>&- || die "could not remove $container"
  fi
  while IFS= read -r entry; do
    remove_host_entries "$entry"
  done < <(jq -c '.[]' <<<"$exports")
  rm -f "$state_file"
  if [ -n "$desired" ]; then
    info "$distro is still configured, so the next synchronisation recreates it; remove its packages with 'rot pkg remove' (or from rot.foreign.packages in Nix) to keep it removed"
  fi
  exit 0
fi

# ---------------------------------------------------------------------------
# Synchronise

inspect_container
state_ready=1

if [ "$quiet" -eq 1 ] && [ "$create" -eq 0 ] && [ "$prev_ok" = true ] && [ "$cid" = "$prev_container" ] &&
  [ "$desired" = "$prev_desired" ] && { [ -n "$cid" ] || [ -z "$desired" ]; } &&
  all_exports_present; then
  finished=1
  exit 0
fi

# A container that was removed or recreated outside Rot starts from scratch:
# its packages are gone, its old launchers are cleaned up below.
stale_exports='{}'
if [ "$cid" != "$prev_container" ]; then
  if [ -n "$prev_container" ]; then
    info "$container was removed or recreated outside Rot; starting from a fresh container"
  fi
  managed=
  bootstrapped=
  stale_exports=$exports
  exports='{}'
fi

write_state false "synchronisation did not finish (it was interrupted or is still running)"

if { [ -n "$desired" ] || [ "$create" -eq 1 ]; } && [ -z "$cid" ]; then
  info "creating $container from $image (the first run downloads the image)"
  "$distrobox" create --yes --no-entry --name "$container" --image "$image" </dev/null 9>&- ||
    fail "could not create $container from $image; check the network connection, then run 'rot pkg sync $distro'"
  inspect_container
  [ -n "$cid" ] || fail "$container was not created"
  write_state false "synchronisation did not finish (it was interrupted or is still running)"
fi

if { [ -n "$desired" ] || [ "$create" -eq 1 ]; } && [ "$bootstrapped" != "$cid" ]; then
  info "setting up $container (the first start installs Distrobox's integration packages and takes a few minutes)"
  steps=$(jq --arg d "$distro" '.[$d].bootstrap // [] | length' "$distros_json")
  for ((i = 0; i < steps; i++)); do
    mapfile -d '' -t cmd < <(jq --raw-output0 --arg d "$distro" --argjson i "$i" '.[$d].bootstrap[$i][]' "$distros_json")
    [ "${#cmd[@]}" -gt 0 ] || fail "$distros_json has an empty bootstrap step $((i + 1)) for $distro"
    in_box "${cmd[@]}" || fail "setting up $container failed at step $((i + 1)) ($(printf '%s ' "${cmd[@]}" | cut -c1-120))"
  done
  bootstrapped=$cid
  write_state false "synchronisation did not finish (it was interrupted or is still running)"
fi

if [ -n "$cid" ]; then
  refresh_installed

  # Packages that should no longer carry launchers: unexport them first,
  # while their files still exist.
  while IFS= read -r pkg; do
    [ -n "$pkg" ] || continue
    if [ -n "$(both "$pkg" "$installed")" ]; then
      unexport_pkg "$pkg" 1
    else
      unexport_pkg "$pkg" 0
    fi
  done < <(minus "$(jq -r 'keys[]' <<<"$exports")" "$desired")

  # Remove only what Rot installed and the configuration no longer lists.
  to_remove=$(both "$(minus "$managed" "$desired")" "$installed")
  if [ -n "$to_remove" ]; then
    mapfile -t pkgs <<<"$to_remove"
    info "removing ${pkgs[*]}"
    load_cmd remove
    if in_box "${cmd[@]}" "${pkgs[@]}"; then
      refresh_installed
    else
      note_error "removing ${pkgs[*]} failed"
    fi
  fi

  to_install=$(minus "$desired" "$installed")
  if [ -n "$to_install" ]; then
    mapfile -t pkgs <<<"$to_install"
    info "installing ${pkgs[*]}"
    load_cmd refresh
    if ! in_box "${cmd[@]}"; then
      note_error "refreshing the package index failed; check the network connection"
    else
      load_cmd install
      install_ok=1
      in_box "${cmd[@]}" "${pkgs[@]}" || {
        install_ok=0
        note_error "installing ${pkgs[*]} failed"
      }
      refresh_installed
      managed=$(lines "$managed"$'\n'"$(both "$to_install" "$installed")")
      missing=$(minus "$to_install" "$installed")
      if [ -n "$missing" ] && [ "$install_ok" -eq 1 ]; then
        note_error "not installed after the install command succeeded: $(lines "$missing" | paste -sd ' ' -); use the exact package names that 'rot pkg search $distro <term>' shows"
      fi
    fi
  fi
  managed=$(both "$managed" "$installed")
  write_state false "synchronisation did not finish (it was interrupted or is still running)"

  # Export launchers for every requested package that is installed. A
  # foreground run re-reads every package's files (after upgrades); the
  # background run only handles new packages and missing launchers.
  while IFS= read -r pkg; do
    [ -n "$pkg" ] || continue
    if [ "$quiet" -eq 0 ] || ! jq -e --arg p "$pkg" 'has($p)' <<<"$exports" >/dev/null || ! exports_present "$pkg"; then
      export_pkg "$pkg"
    fi
  done < <(both "$desired" "$installed")
else
  # No container and nothing requested: forget what it held.
  managed=
  while IFS= read -r entry; do
    remove_host_entries "$entry"
  done < <(jq -c '.[]' <<<"$exports")
  exports='{}'
fi

# Launchers left from a container that no longer exists, unless the new
# container exported the same file again.
if [ "$stale_exports" != '{}' ]; then
  keep=$(jq -c '{apps: [.[].apps[]], bins: [.[].bins[]]}' <<<"$exports")
  remove_host_entries "$(jq -c --argjson keep "$keep" \
    '{apps: ([.[].apps[]] - $keep.apps), bins: ([.[].bins[]] - $keep.bins)}' <<<"$stale_exports")"
fi

last_sync=$(date +%s)
if [ "${#errors[@]}" -gt 0 ]; then
  more=
  [ "${#errors[@]}" -eq 1 ] || more=" (and $((${#errors[@]} - 1)) more problem(s); run 'rot pkg sync $distro' to see them)"
  fail "${errors[0]}$more"
fi

write_state true ""
finished=1
info "up to date"
