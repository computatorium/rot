# rot-foreign-sync: reconcile the user's Rot-managed Distrobox container for
# one distribution with /etc/rot/foreign/<distro>.json (packages and
# third-party repositories). Body of a writeShellApplication (bash with
# errexit, nounset, pipefail); see modules/groups/foreign-packages.nix and
# docs/foreign-packages.md.
#
#   rot-foreign-sync [--quiet] <distro>   synchronise (run as the user)
#   rot-foreign-sync --create <distro>    synchronise, and create and set up
#                                         the container even when nothing is
#                                         declared (for `rot pkg search`)
#   rot-foreign-sync --upgrade <distro>   synchronise and upgrade everything
#                                         in the container
#   rot-foreign-sync --check-repos <distro>
#                                         fetch every declared repository's
#                                         signing key, check its fingerprint
#                                         and that the repository answers;
#                                         changes nothing
#   rot-foreign-sync --clean <distro>     delete downloaded packages and
#                                         build files in the container
#   rot-foreign-sync --purge <distro>     delete the container, its exports
#                                         and the state for this user
#
# Everything distribution-specific comes from /etc/rot/foreign/distros.json.
# The container is `rot-<distro>`. State is
# $XDG_STATE_HOME/rot/foreign/<distro>.json, written atomically; the verified
# repository keys and definitions are kept in <distro>/ beside it and the
# package managers' output of the last run in <distro>.log. Rot only removes
# packages and repositories it added itself. --quiet is the background mode
# of rot-foreign@<distro>.service: it returns at once when the declaration
# is unchanged since the last run, so a login starts no container and uses
# no network; a failed run is retried at login once six hours have passed.
# A foreground run always reconciles fully and re-checks repository keys.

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
readonly retry_after=21600

mode=sync
quiet=0
create=0
distro=

usage() {
  printf 'usage: %s [--quiet] [--create] [--upgrade] <distro>\n       %s --check-repos|--clean|--purge <distro>\n' "$prog" "$prog"
}

die() {
  printf '%s: %s\n' "$prog" "$*" >&2
  exit 1
}

while [ $# -gt 0 ]; do
  case $1 in
    --quiet) quiet=1 ;;
    --create) create=1 ;;
    --upgrade) mode=upgrade ;;
    --purge) mode=purge ;;
    --clean) mode=clean ;;
    --check-repos) mode=check ;;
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
  die "unknown distribution '$distro' (known: $(jq -r 'keys | join(", ")' "$distros_json"))"
image=$(jq -r --arg d "$distro" '.[$d].image // ""' "$distros_json")
[ -n "$image" ] ||
  die "$distro is not available on $(uname -m): $(jq -r --arg d "$distro" '.[$d].unavailable // "it has no container image for this architecture"' "$distros_json")"
[ -x "$distrobox" ] || die "$distrobox is missing; apply the configuration with the foreign-packages group enabled"

user=$(id -un)
container=rot-$distro
dname=$(jq -r --arg d "$distro" '.[$d].name' "$distros_json")
error_re=$(jq -r --arg d "$distro" '.[$d].errorPattern // "^(E|ERROR|Error|error)[: ]"' "$distros_json")
apps_dir=$HOME/.local/share/applications
bin_dir=$HOME/.local/bin
state_dir=${XDG_STATE_HOME:-$HOME/.local/state}/rot/foreign
state_file=$state_dir/$distro.json
log_file=$state_dir/$distro.log
files_dir=$state_dir/$distro
desired_file=$etc_dir/$distro.json

# Desired packages and repositories for this user. A missing file means the
# distribution is not configured (any more): what Rot added is removed.
desired=
desired_repos='[]'
if [ -e "$desired_file" ]; then
  jq -e 'type == "object"' "$desired_file" >/dev/null 2>&1 || die "$desired_file is not valid JSON"
  if jq -e --arg u "$user" '(.users // []) | index($u) != null' "$desired_file" >/dev/null; then
    desired=$(jq -r '(.packages // [])[]' "$desired_file" | sort -u)
    desired_repos=$(jq -cS '(.repos // []) | sort_by(.name)' "$desired_file")
  elif [ "$create" -eq 0 ] && [ "$mode" != purge ]; then
    info "$user is not in the users list of $desired_file; nothing to do"
    exit 0
  fi
  while IFS= read -r p; do
    [ -z "$p" ] || [[ $p =~ $name_re ]] || die "invalid package name '$p' in $desired_file"
  done <<<"$desired"
  jq -e 'all(.[]; (.name | type == "string" and test("^[A-Za-z0-9][A-Za-z0-9._+-]*$")) and (.kind | IN("url", "ppa", "copr", "obs")))' <<<"$desired_repos" >/dev/null ||
    die "$desired_file has an invalid repository entry"
elif [ ! -e "$state_file" ] && [ "$create" -eq 0 ] && [ "$mode" = sync ]; then
  info "not configured; nothing to do"
  exit 0
fi

# ---------------------------------------------------------------------------
# Helpers on newline-separated, sorted, unique lists

lines() { printf '%s\n' "$1" | sed '/^$/d' | sort -u; }
minus() { comm -23 <(lines "$1") <(lines "$2"); }
both() { comm -12 <(lines "$1") <(lines "$2"); }
lines_json() { lines "$1" | jq -Rnc '[inputs]'; }

# argv from distros.json into the array `cmd`; every element equal to the
# name of a `{placeholder}=value` argument is replaced by the value.
cmd=()
load_argv() { # <jq path below .[$d]> [{name}=value...]
  local path=$1 i arg
  shift
  cmd=()
  mapfile -d '' -t cmd < <(jq --raw-output0 --arg d "$distro" ".[\$d]$path // [] | .[]" "$distros_json")
  for ((i = 0; i < ${#cmd[@]}; i++)); do
    for arg in "$@"; do
      [ "${cmd[i]}" != "${arg%%=*}" ] || cmd[i]=${arg#*=}
    done
  done
}
load_cmd() {
  load_argv ".commands.$1"
  [ "${#cmd[@]}" -gt 0 ] || fail "$distros_json has no '$1' command for $distro"
}

# Run a command inside the container, never interactive. The lock
# descriptor is closed so that container processes started on the way
# (conmon, the container's init) never hold the lock.
in_box() {
  "$distrobox" enter --name "$container" --no-tty --no-workdir -- "$@" </dev/null 9>&-
}

errors=()
note_error() {
  errors+=("$*")
  printf '%s: %s: %s\n' "$prog" "$distro" "$*" >&2
}

# Runs a package-manager command in the container with its output on the
# terminal (or in the journal) and in the log. On failure it records one
# line: what failed, the package manager's own error lines and where the
# log is, and prints the last lines of the output again.
run_logged() { # <what> <argv...>
  local what=$1 start rc=0 found
  shift
  start=$(($(wc -l <"$log_file") + 1))
  printf '### %s: %s\n' "$(date '+%F %T')" "$what" >>"$log_file"
  in_box "$@" 2>&1 | tee -a "$log_file" || rc=$?
  [ "$rc" -ne 0 ] || return 0
  found=$(tail -n "+$start" "$log_file" | sed 's/\x1b\[[0-9;]*[A-Za-z]//g; s/\r//g' |
    grep -E -- "$error_re" | awk '!seen[$0]++' | head -n 3 | paste -sd ' ' - || true)
  {
    printf '%s: %s: %s failed (status %s); the last lines of %s:\n' "$prog" "$distro" "$what" "$rc" "$log_file"
    tail -n "+$start" "$log_file" | sed 's/\x1b\[[0-9;]*[A-Za-z]//g; s/\r//g; /^[[:space:]]*$/d' |
      tail -n 12 | sed 's/^/  | /'
  } >&2
  errors+=("$what failed${found:+: $found}; the full output is in $log_file")
  return "$rc"
}

# ---------------------------------------------------------------------------
# Lock and state

mkdir -p "$state_dir"
if [ "$mode" != check ]; then
  exec 9>"$XDG_RUNTIME_DIR/rot-foreign-$distro.lock"
  if ! flock -n 9; then
    info "waiting for another synchronisation of $distro to finish"
    flock 9
  fi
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
prev_repos=$(jq -cS '(.desiredRepos // []) | sort_by(.name)' <<<"$state")
prev_attempt=$(st '.lastAttempt // 0')
last_sync=$(st '.lastSync // 0')
managed=$(lines "$(st '(.managed // [])[]')")
exports=$(jq -c '.exports // {}' <<<"$state")
repos=$(jq -c '.repos // {}' <<<"$state")
cid=$prev_container
bootstrapped=$(st '.bootstrapped // ""')
attempt=$(date +%s)

# exports: { "<package>": { "apps": [container paths], "bins": [container paths] } }
# exported (interface view): the host files those entries created.
# repos: { "<name>": { spec, fingerprint, url, file, key, checked } }, the
# repositories Rot added to the container.
write_state() {
  local ok=$1 err=$2 tmp
  tmp=$(mktemp "$state_dir/.$distro.json.XXXXXX")
  if jq -n \
    --argjson managed "$(lines_json "$managed")" \
    --argjson desired "$(lines_json "$desired")" \
    --argjson desiredRepos "$desired_repos" \
    --argjson exports "$exports" \
    --argjson repos "$repos" \
    --arg container "$cid" \
    --arg bootstrapped "$bootstrapped" \
    --arg image "$image" \
    --argjson ok "$ok" \
    --arg error "$err" \
    --argjson lastSync "$last_sync" \
    --argjson lastAttempt "$attempt" \
    --arg log "$log_file" \
    --arg appsDir "$apps_dir" \
    --arg binDir "$bin_dir" \
    --arg box "$container" \
    '{
      managed: $managed,
      exported: {
        apps: ([$exports[] | .apps[] | "\($appsDir)/\($box)-\(split("/") | last)"] | unique),
        bins: ([$exports[] | .bins[] | "\($binDir)/\(split("/") | last)"] | unique)
      },
      repos: $repos,
      lastSync: $lastSync,
      lastAttempt: $lastAttempt,
      ok: $ok,
      error: $error,
      log: $log,
      container: $container,
      image: $image,
      bootstrapped: $bootstrapped,
      desired: $desired,
      desiredRepos: $desiredRepos,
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
work_dir=
on_exit() {
  local rc=$?
  [ -z "$work_dir" ] || rm -rf "$work_dir"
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
# Repositories: keys and definitions are fetched and verified on the host
# (pinned curl and GnuPG, identical for every distribution), kept in
# $files_dir, and copied into the container. Functions that can fail for a
# reason the user must see set `why` and return 1.

why=
rspec() { jq -r --arg n "$1" --arg k "$2" '.[] | select(.name == $n) | .[$k] // empty | if type == "array" then join(" ") else . end' <<<"$desired_repos"; }
repo_label() { # <name>
  if [ "$(rspec "$1" kind)" = url ]; then
    printf 'repository %s (%s)' "$1" "$(rspec "$1" url)"
  else
    printf 'repository %s (%s:%s)' "$1" "$(rspec "$1" kind)" "$(rspec "$1" source)"
  fi
}
repo_conf() { jq -r --arg d "$distro" --arg k "$1" '.[$d].repos[$k] // empty' "$distros_json"; }

fetch() { # <url> <file> <what>
  local err
  if err=$(curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location \
    --connect-timeout 15 --max-time 120 --retry 2 --output "$2" -- "$1" 2>&1); then
    return 0
  fi
  why="could not download $3 from $1: $(printf '%s\n' "$err" | sed '/^$/d' | tail -n 1)"
  return 1
}

# Whether a repository URL answers (http or https: the metadata is signed).
reachable() { # <url>
  curl --proto '=http,https' --fail --silent --location --connect-timeout 15 --max-time 60 \
    --range 0-0 --output /dev/null -- "$1"
}

os_release=
load_os() {
  [ -z "$os_release" ] || return 0
  os_release=$(in_box cat /etc/os-release) && [ -n "$os_release" ] ||
    { why="could not read /etc/os-release in $container"; return 1; }
}
os_value() { printf '%s\n' "$os_release" | sed -n "s/^$1=//p" | tr -d '"' | head -n 1; }

# Resolves a declared repository into r_url, r_key_url (or a downloaded
# r_key_file), r_authority (the fingerprint a service vouches for over
# HTTPS), r_suites and r_components.
r_url='' r_key_url='' r_key_file='' r_authority='' r_suites='' r_components=''
resolve_repo() { # <name>
  local name=$1 kind source owner project codename version text
  kind=$(rspec "$name" kind)
  source=$(rspec "$name" source)
  r_url='' r_key_url='' r_key_file='' r_authority='' r_suites='' r_components=''
  load_os || return 1
  case $kind in
    url)
      r_url=$(rspec "$name" url)
      r_key_url=$(rspec "$name" key)
      r_suites=$(rspec "$name" suites)
      r_components=$(rspec "$name" components)
      if [[ $r_suites == *"{codename}"* ]]; then
        codename=$(os_value VERSION_CODENAME)
        [ -n "$codename" ] || { why="$container does not report its release codename"; return 1; }
        r_suites=${r_suites//\{codename\}/$codename}
      fi
      ;;
    ppa)
      owner=${source%%/*}
      project=${source#*/}
      codename=$(os_value UBUNTU_CODENAME)
      [ -n "$codename" ] || codename=$(os_value VERSION_CODENAME)
      [ -n "$codename" ] || { why="$container does not report its Ubuntu release codename"; return 1; }
      text=$work_dir/$name.lp.json
      fetch "https://api.launchpad.net/devel/~$owner/+archive/ubuntu/$project" "$text" "the PPA's description" ||
        return 1
      r_authority=$(jq -r '.signing_key_fingerprint // empty' "$text" | tr 'a-f' 'A-F')
      [[ $r_authority =~ ^[0-9A-F]{40}([0-9A-F]{24})?$ ]] ||
        { why="Launchpad reports no signing key for this PPA (is it private or still empty?)"; return 1; }
      r_key_file=$work_dir/$name.key
      if ! { fetch "$(jq -r .self_link "$text")?ws.op=getSigningKeyData" "$text.key" "the PPA's key" &&
        jq -r 'strings' "$text.key" >"$r_key_file" 2>/dev/null && [ -s "$r_key_file" ]; }; then
        fetch "https://keyserver.ubuntu.com/pks/lookup?op=get&options=mr&exact=on&search=0x$r_authority" \
          "$r_key_file" "the PPA's key" || return 1
      fi
      r_url=https://ppa.launchpadcontent.net/$owner/$project/ubuntu
      r_suites=$codename
      r_components=main
      ;;
    copr)
      owner=${source%%/*}
      project=${source#*/}
      version=$(os_value VERSION_ID)
      [ -n "$version" ] || { why="$container does not report its Fedora version"; return 1; }
      [[ $owner != @* ]] || owner=g/${owner#@}
      text=$work_dir/$name.repo
      fetch "https://copr.fedorainfracloud.org/coprs/$owner/$project/repo/fedora-$version/" "$text" \
        "the project's repository file (does it exist and build for Fedora $version?)" || return 1
      r_url=$(sed -n 's/^baseurl=//p' "$text" | head -n 1)
      r_key_url=$(sed -n 's/^gpgkey=//p' "$text" | head -n 1)
      [ -n "$r_url" ] && [[ $r_key_url == https://* ]] ||
        { why="COPR returned no usable repository definition"; return 1; }
      ;;
    obs)
      project=${source%/*}
      r_url=https://download.opensuse.org/repositories/${project//:/:\/}/${source##*/}/
      r_key_url=${r_url}repodata/repomd.xml.key
      ;;
  esac
}

# Imports a downloaded key into a throwaway keyring and exports exactly the
# expected primary key (with its subkeys) to <out>; sets k_fpr. The expected
# fingerprint is the pinned one, else the one the service vouches for, else
# the one trusted before; with none, the file must hold exactly one key
# (trust on first use).
k_fpr=
verify_key() { # <file> <pinned> <authority> <known> <armored 0|1> <out>
  local file=$1 pinned=$2 authority=$3 known=$4 armored=$5 out=$6 home keys found all
  home=$(mktemp -d "$work_dir/gpg.XXXXXX")
  : >"$home/common.conf"
  gpg --homedir "$home" --batch --no-tty --quiet --no-autostart --import "$file" >/dev/null 2>&1 ||
    { why="the downloaded key file is not an OpenPGP key"; return 1; }
  keys=$(gpg --homedir "$home" --batch --no-autostart --with-colons --fingerprint --list-keys 2>/dev/null |
    awk -F: '$1 == "pub" { v = $2; p = 1; next } $1 == "fpr" && p { print $10 ":" v; p = 0 }')
  all=$(printf '%s\n' "$keys" | cut -d: -f1 | sed '/^$/d' | paste -sd ' ' -)
  if [ -n "$pinned" ] && [ -n "$authority" ] && [ "$pinned" != "$authority" ]; then
    why="the declared fingerprint $pinned is not the key the service publishes ($authority)"
    return 1
  fi
  k_fpr=${pinned:-${authority:-$known}}
  if [ -z "$k_fpr" ]; then
    [ "$(wc -w <<<"$all")" -eq 1 ] ||
      { why="the key file holds several keys ($all); declare the fingerprint of the one to trust"; return 1; }
    k_fpr=$all
  fi
  found=$(printf '%s\n' "$keys" | grep "^$k_fpr:" || true)
  if [ -z "$found" ]; then
    if [ -z "$pinned$authority" ]; then
      why="its signing key changed: Rot trusted $known, the repository now serves $all; only if the publisher announced this change, declare the new fingerprint for it"
    else
      why="the key has fingerprint $all, not the expected $k_fpr"
    fi
    return 1
  fi
  case ${found#*:} in
    e) why="its key $k_fpr has expired; the publisher has to extend it" && return 1 ;;
    r) why="its key $k_fpr is revoked" && return 1 ;;
  esac
  if [ "$armored" -eq 1 ]; then
    gpg --homedir "$home" --batch --no-autostart --armor --export "$k_fpr" >"$out" 2>/dev/null
  else
    gpg --homedir "$home" --batch --no-autostart --export "$k_fpr" >"$out" 2>/dev/null
  fi
  [ -s "$out" ] || { why="could not export the key $k_fpr"; return 1; }
}

# The definition text of a resolved repository.
render_repo() { # <name> <key path in the container>
  case $(repo_conf format) in
    deb822)
      printf 'Types: deb\nURIs: %s\nSuites: %s\n' "$r_url" "$r_suites"
      [ -z "$r_components" ] || printf 'Components: %s\n' "$r_components"
      printf 'Signed-By: %s\n' "$2"
      ;;
    rpm-md)
      printf '[rot-%s]\nname=%s (Rot)\nbaseurl=%s\nenabled=1\ngpgcheck=1\ngpgkey=file://%s\ntype=rpm-md\n' \
        "$1" "$1" "$r_url" "$2"
      ;;
    pacman)
      printf '[%s]\nServer = %s\n' "$1" "$r_url"
      ;;
  esac
}

# Metadata URLs that show a resolved repository answers for this release and
# architecture, with the package manager's variables filled in.
probe_urls() { # <name>
  local u arch suite
  arch=$(uname -m)
  case $(repo_conf format) in
    deb822)
      suite=${r_suites%% *}
      if [ -z "$r_components" ]; then
        u=${r_url%/}/$suite
      else
        u=${r_url%/}/dists/$suite/
      fi
      printf '%s\n' "${u}InRelease" "${u}Release"
      ;;
    rpm-md)
      u=${r_url//\$basearch/$arch}
      u=${u//\$releasever/$(os_value VERSION_ID)}
      printf '%s\n' "${u%/}/repodata/repomd.xml"
      ;;
    pacman)
      u=${r_url//\$repo/$1}
      u=${u//\$arch/$arch}
      printf '%s\n' "${u%/}/$1.db"
      ;;
  esac
}

# Paths of the host's files as the container sees them: the home directory
# is shared, everything else is under /run/host.
boxed() { case $1 in "$HOME"/*) printf '%s' "$1" ;; *) printf '/run/host%s' "$1" ;; esac; }

# Fetches, verifies and renders one repository; leaves the key and the
# definition as $p_key.new and $p_def.new and sets p_fpr, p_def, p_key (host
# files), p_def_dst, p_key_dst (container paths), p_url and p_probe.
p_fpr='' p_def='' p_key='' p_def_dst='' p_key_dst='' p_url='' p_probe=''
prepare_repo() { # <name>
  local name=$1 armored=0 ext=gpg u
  mkdir -p "$files_dir/keys" "$files_dir/repos"
  resolve_repo "$name" || return 1
  if [ "$(repo_conf keyFormat)" = armored ]; then
    armored=1
    ext=asc
  fi
  if [ -z "$r_key_file" ]; then
    r_key_file=$work_dir/$name.key
    fetch "$r_key_url" "$r_key_file" "its signing key" || return 1
  fi
  p_key=$files_dir/keys/rot-$name.$ext
  verify_key "$r_key_file" "$(rspec "$name" fingerprint)" "$r_authority" \
    "$(jq -r --arg n "$name" '.[$n].fingerprint // empty' <<<"$repos")" "$armored" "$p_key.new" || return 1
  p_fpr=$k_fpr
  p_key_dst=$(repo_conf keyDir)/rot-$name.$ext
  p_def_dst=$(repo_conf dir)/rot-$name.$(repo_conf ext)
  p_def=$files_dir/repos/rot-$name.$(repo_conf ext)
  render_repo "$name" "$p_key_dst" >"$p_def.new"
  p_url=$r_url
  p_probe=
  while IFS= read -r u; do
    if reachable "$u"; then
      p_probe=$u
      break
    fi
  done < <(probe_urls "$name")
  [ -n "$p_probe" ] || {
    why="$(probe_urls "$name" | head -n 1) does not answer; does the repository publish for this release and $(uname -m)?"
    return 1
  }
}

# Adds or updates one repository in the container. Never overwrites a file
# Rot did not create; rewrites nothing when key and definition are unchanged
# and still in place.
repos_changed=0
add_repo() { # <name>
  local name=$1 spec known old_fpr
  if ! prepare_repo "$name"; then
    note_error "$(repo_label "$name"): $why"
    return 0
  fi
  known=$(jq -e --arg n "$name" 'has($n)' <<<"$repos" >/dev/null && echo 1 || echo 0)
  spec=$(jq -cS --arg n "$name" '.[] | select(.name == $n)' <<<"$desired_repos")
  if [ "$known" -eq 1 ] && cmp -s "$p_key.new" "$p_key" && cmp -s "$p_def.new" "$p_def" &&
    in_box test -e "$p_def_dst" -a -e "$p_key_dst"; then
    rm -f "$p_key.new" "$p_def.new"
  else
    if [ "$known" -eq 0 ] && in_box test -e "$p_def_dst"; then
      note_error "$(repo_label "$name"): $p_def_dst already exists in $container and was not added by Rot; remove it there or name the repository differently"
      return 0
    fi
    mv -f "$p_key.new" "$p_key"
    mv -f "$p_def.new" "$p_def"
    load_argv .repos.setup
    if [ "${#cmd[@]}" -gt 0 ] && ! in_box "${cmd[@]}"; then
      note_error "$(repo_label "$name"): preparing the package manager for third-party repositories failed"
      return 0
    fi
    # shellcheck disable=SC2016 # expanded by the container's shell
    if ! in_box sudo sh -c 'install -D -m 0644 "$1" "$2"' sh "$(boxed "$p_key")" "$p_key_dst"; then
      note_error "$(repo_label "$name"): could not install its key in $container"
      return 0
    fi
    load_argv .repos.trust "{key}=$p_key_dst" "{fingerprint}=$p_fpr"
    if [ "${#cmd[@]}" -gt 0 ] && ! in_box "${cmd[@]}"; then
      note_error "$(repo_label "$name"): the package manager did not accept its key $p_fpr"
      return 0
    fi
    # shellcheck disable=SC2016 # expanded by the container's shell
    if ! in_box sudo sh -c 'install -D -m 0644 "$1" "$2"' sh "$(boxed "$p_def")" "$p_def_dst"; then
      note_error "$(repo_label "$name"): could not install its definition in $container"
      return 0
    fi
    info "$(repo_label "$name") added, signed by $p_fpr"
    repos_changed=1
    old_fpr=$(jq -r --arg n "$name" '.[$n].fingerprint // empty' <<<"$repos")
    if [ -n "$old_fpr" ] && [ "$old_fpr" != "$p_fpr" ]; then
      untrust_unused "$name" "$old_fpr"
    fi
  fi
  repos=$(jq -c --arg n "$name" --argjson spec "$spec" --arg fpr "$p_fpr" --arg url "$p_url" \
    --arg file "$p_def_dst" --arg key "$p_key_dst" --argjson t "$(date +%s)" \
    '.[$n] = {spec: $spec, fingerprint: $fpr, url: $url, file: $file, key: $key, checked: $t}' <<<"$repos")
}

# Withdraws trust in a key that no other repository Rot added uses.
untrust_unused() { # <name> <fingerprint>
  if ! jq -e --arg n "$1" --arg f "$2" 'to_entries | any(.key != $n and .value.fingerprint == $f)' <<<"$repos" >/dev/null; then
    load_argv .repos.untrust "{fingerprint}=$2"
    [ "${#cmd[@]}" -eq 0 ] || in_box "${cmd[@]}" || true
  fi
}

remove_repo() { # <name>
  local name=$1 fpr file key
  fpr=$(jq -r --arg n "$name" '.[$n].fingerprint // empty' <<<"$repos")
  file=$(jq -r --arg n "$name" '.[$n].file // empty' <<<"$repos")
  key=$(jq -r --arg n "$name" '.[$n].key // empty' <<<"$repos")
  info "removing repository $name"
  # shellcheck disable=SC2016 # expanded by the container's shell
  if ! in_box sudo sh -c 'rm -f -- "$@"' sh ${file:+"$file"} ${key:+"$key"}; then
    note_error "could not remove repository $name ($file) from $container"
    return 0
  fi
  [ -z "$fpr" ] || untrust_unused "$name" "$fpr"
  rm -f "$files_dir/repos/rot-$name".* "$files_dir/keys/rot-$name".*
  repos=$(jq -c --arg n "$name" 'del(.[$n])' <<<"$repos")
  repos_changed=1
}

# Removes repositories no longer declared and adds new or changed ones; a
# foreground run also re-checks the others (keys get extended or rotated).
sync_repos() {
  local name names
  names=$(jq -r '.[].name' <<<"$desired_repos")
  while IFS= read -r name; do
    [ -z "$name" ] || remove_repo "$name"
  done < <(minus "$(jq -r 'keys[]' <<<"$repos")" "$names")
  while IFS= read -r name; do
    [ -n "$name" ] || continue
    if [ "$quiet" -eq 0 ] || ! jq -e --arg n "$name" \
      --argjson spec "$(jq -cS --arg n "$name" '.[] | select(.name == $n)' <<<"$desired_repos")" \
      '.[$n].spec == $spec' <<<"$repos" >/dev/null; then
      add_repo "$name"
    fi
  done <<<"$names"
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

if [ "$mode" = purge ]; then
  inspect_container
  if [ -n "$cid" ]; then
    info "removing container $container and its exported launchers"
    "$distrobox" rm --force "$container" </dev/null 9>&- || die "could not remove $container"
  fi
  while IFS= read -r entry; do
    remove_host_entries "$entry"
  done < <(jq -c '.[]' <<<"$exports")
  rm -rf "$state_file" "$log_file" "$files_dir"
  if [ -n "$desired$(jq -r '.[].name' <<<"$desired_repos")" ]; then
    info "$distro is still configured, so the next synchronisation recreates it; remove its packages and repositories with 'rot pkg remove' and 'rot pkg repo remove' (or from rot.foreign in Nix) to keep it removed"
  fi
  exit 0
fi

# ---------------------------------------------------------------------------
# --clean

if [ "$mode" = clean ]; then
  inspect_container
  if [ -z "$cid" ]; then
    info "$container does not exist; nothing to clean"
    exit 0
  fi
  load_cmd clean
  touch "$log_file"
  info "deleting downloaded packages and build files in $container"
  run_logged "cleaning $container" "${cmd[@]}" || exit 1
  exit 0
fi

work_dir=$(mktemp -d "${TMPDIR:-/tmp}/rot-foreign-$distro.XXXXXX")

# ---------------------------------------------------------------------------
# --check-repos

if [ "$mode" = check ]; then
  if [ "$desired_repos" = '[]' ]; then
    printf 'No repositories are declared for %s.\n' "$distro"
    exit 0
  fi
  inspect_container
  [ -n "$cid" ] || die "$container does not exist yet; 'rot pkg sync $distro' creates it"
  files_dir=$work_dir/files
  problems=0
  while IFS= read -r name; do
    if prepare_repo "$name"; then
      printf 'ok       %s\n         key %s, %s answers\n' "$(repo_label "$name")" "$p_fpr" "$p_probe"
    else
      printf 'problem  %s\n         %s\n' "$(repo_label "$name")" "$why"
      problems=$((problems + 1))
    fi
  done < <(jq -r '.[].name' <<<"$desired_repos")
  exit $((problems > 0))
fi

# ---------------------------------------------------------------------------
# Synchronise

inspect_container
state_ready=1

if [ "$quiet" -eq 1 ] && [ "$create" -eq 0 ] && [ "$mode" = sync ] && [ "$cid" = "$prev_container" ] &&
  [ "$desired" = "$prev_desired" ] && [ "$desired_repos" = "$prev_repos" ] &&
  { [ -n "$cid" ] || [ -z "$desired" ]; } && all_exports_present &&
  { [ "$prev_ok" = true ] || [ $((attempt - prev_attempt)) -lt "$retry_after" ]; }; then
  finished=1
  exit 0
fi

# A container that was removed or recreated outside Rot starts from scratch:
# its packages and repositories are gone, its old launchers are cleaned up
# below.
stale_exports='{}'
if [ "$cid" != "$prev_container" ]; then
  if [ -n "$prev_container" ]; then
    info "$container was removed or recreated outside Rot; starting from a fresh container"
  fi
  managed=
  bootstrapped=
  repos='{}'
  stale_exports=$exports
  exports='{}'
fi

: >"$log_file"
write_state false "synchronisation did not finish (it was interrupted or is still running)"

if { [ -n "$desired" ] || [ "$create" -eq 1 ]; } && [ -z "$cid" ]; then
  info "creating $container from $image (the first run downloads the image)"
  "$distrobox" create --yes --no-entry --name "$container" --image "$image" </dev/null 9>&- ||
    fail "could not create $container from $image; check the network connection, then run 'rot pkg sync $distro'"
  inspect_container
  [ -n "$cid" ] || fail "$container was not created"
  write_state false "synchronisation did not finish (it was interrupted or is still running)"
fi

if [ -n "$cid" ] && [ "$bootstrapped" != "$cid" ]; then
  info "setting up $container (the first start installs Distrobox's integration packages and takes a few minutes)"
  steps=$(jq --arg d "$distro" '.[$d].bootstrap // [] | length' "$distros_json")
  for ((i = 0; i < steps; i++)); do
    load_argv ".bootstrap[$i]"
    [ "${#cmd[@]}" -gt 0 ] || fail "$distros_json has an empty bootstrap step $((i + 1)) for $distro"
    run_logged "setting up $container (step $((i + 1)) of $steps)" "${cmd[@]}" || fail "${errors[-1]}"
  done
  bootstrapped=$cid
  write_state false "synchronisation did not finish (it was interrupted or is still running)"
fi

if [ -n "$cid" ]; then
  sync_repos
  write_state false "synchronisation did not finish (it was interrupted or is still running)"

  refreshed=0
  if [ "$repos_changed" -eq 1 ]; then
    load_cmd refresh
    run_logged "refreshing the package index" "${cmd[@]}" && refreshed=1
  fi

  if [ "$mode" = upgrade ]; then
    load_cmd upgrade
    info "upgrading every package in $container"
    run_logged "upgrading $container" "${cmd[@]}" && refreshed=1
  fi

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
    run_logged "removing ${pkgs[*]}" "${cmd[@]}" "${pkgs[@]}" || true
    refresh_installed
  fi

  to_install=$(minus "$desired" "$installed")
  if [ -n "$to_install" ]; then
    mapfile -t pkgs <<<"$to_install"
    info "installing ${pkgs[*]}"
    load_cmd refresh
    if [ "$refreshed" -eq 1 ] || run_logged "refreshing the package index" "${cmd[@]}"; then
      # One transaction; when it fails, one package at a time, so that a
      # single broken package (an AUR build, a typo) does not hold back
      # the others and the error names it.
      load_cmd install
      failed=
      if ! run_logged "installing ${pkgs[*]}" "${cmd[@]}" "${pkgs[@]}"; then
        if [ "${#pkgs[@]}" -gt 1 ]; then
          unset 'errors[-1]'
          info "installing one package at a time to find the one that fails"
          for p in "${pkgs[@]}"; do
            run_logged "installing $p" "${cmd[@]}" "$p" || failed+=$'\n'$p
          done
        else
          failed=${pkgs[0]}
        fi
      fi
      refresh_installed
      managed=$(lines "$managed"$'\n'"$(both "$to_install" "$installed")")
      missing=$(minus "$(minus "$to_install" "$installed")" "$failed")
      if [ -n "$missing" ]; then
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
  repos='{}'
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
