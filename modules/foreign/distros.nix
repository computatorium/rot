# Distributions offered by the `foreign-packages` group: plain data, read by
# modules/groups/foreign-packages.nix and published as
# /etc/rot/foreign/distros.json for `rot pkg` and `rot doctor`.
#
# Each entry:
#
#   name       display name (also the label on exported launcher entries)
#   image      per Nix system: an image reference, or null when the
#              distribution publishes no official image for that
#              architecture. Tags move (`latest`); Rot pins nothing inside
#              containers. The image is only used when the container is
#              created; afterwards the container is updated in place with
#              `rot pkg upgrade`.
#   commands   argv lists run inside the container as the user (commands
#              that need root start with `sudo`, which Distrobox makes
#              passwordless). For install, remove and listFiles the package
#              names are appended to the argv; for search one term is
#              appended; the other commands take no arguments. Commands
#              that need a pipeline use `sh -c '<script>' sh`, so appended
#              names arrive as "$@".
#     refresh       update the package index
#     install       install packages (non-interactive)
#     remove        remove packages and the dependencies they alone needed
#     upgrade       refresh and upgrade everything (self-contained)
#     search        search the repositories (and the AUR on Arch)
#     listExplicit  every installed package name, one per line. It lists all
#                   installed packages, not only explicitly installed ones,
#                   so a requested package that is already present as a
#                   dependency counts as installed (the name is kept from the
#                   shared interface).
#     listFiles     absolute paths of the files of the given package, one per
#                   line (called with one package)
#     outdated      refresh the index and list pending upgrades without
#                   changing anything (`rot pkg upgrade --dry-run`)
#     clean         delete downloaded packages and build files (`rot pkg clean`)
#     review        (arch only) print what changed in an AUR package's build
#                   files since the version built here, else its PKGBUILD
#   errorPattern  extended regular expression matching the package manager's
#                 own error lines; the first matches become the one-line error
#                 that `rot pkg list` and `rot doctor` show
#   bootstrap  argv lists run once after the container is created, in order
#   repos      third-party repositories (`rot.foreign.repos`):
#     kinds       the kinds this distribution accepts: url (any signed
#                 repository), ppa (Ubuntu), copr (Fedora), obs (openSUSE)
#     format      the definition file written for each: deb822, rpm-md, pacman
#     dir, ext    where definition files go: <dir>/rot-<name>.<ext>
#     keyDir      where verified signing keys go: <keyDir>/rot-<name>.<gpg|asc>
#     keyFormat   binary (an OpenPGP keyring) or armored
#     setup       argv run once before a repository is added (may be absent)
#     trust       argv run after the key file is in place, untrust after a
#                 repository is removed; {key} is the key file and
#                 {fingerprint} the key's fingerprint
#
# Images (verified against the registries' manifest lists, December 2026):
#   archlinux   docker.io/library/archlinux     amd64 only. Arch Linux ARM is
#               a separate project without an official image, so `arch` is
#               not offered on aarch64-linux.
#   debian      docker.io/library/debian        amd64, arm64 (current stable)
#   ubuntu      docker.io/library/ubuntu        amd64, arm64 (current LTS)
#   fedora      docker.io/library/fedora        amd64, arm64 (built by Fedora)
#   opensuse    registry.opensuse.org/opensuse/tumbleweed: openSUSE's own
#               registry (no Docker Hub pull limits); amd64 and arm64, the
#               same OBS builds mirrored as docker.io/opensuse/tumbleweed
#   alpine      docker.io/library/alpine        amd64, arm64
#   void        ghcr.io/void-linux/void-glibc-full  amd64, arm64
# All of them are listed as tested in Distrobox's docs/compatibility.md.
# The Arch Linux image strips pacman's local signing key (archlinux-docker
# README), so trusting a third-party repository key first runs
# `pacman-key --init`.
let
  aptEnv = [
    "sudo"
    "env"
    "DEBIAN_FRONTEND=noninteractive"
  ];
  # Keep existing configuration files on upgrades instead of prompting.
  dpkgKeepConfig = [
    "-o"
    "Dpkg::Options::=--force-confdef"
    "-o"
    "Dpkg::Options::=--force-confold"
  ];
  apt = {
    refresh = aptEnv ++ [
      "apt-get"
      "update"
    ];
    install =
      aptEnv
      ++ [
        "apt-get"
        "install"
        "-y"
      ]
      ++ dpkgKeepConfig;
    remove = aptEnv ++ [
      "apt-get"
      "remove"
      "-y"
      "--autoremove"
    ];
    upgrade = aptEnv ++ [
      "sh"
      "-c"
      "apt-get update && apt-get full-upgrade -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold"
    ];
    search = [
      "apt-cache"
      "search"
    ];
    listExplicit = [
      "sh"
      "-c"
      "dpkg-query -W -f '\${db:Status-Status} \${Package}\\n' | awk '$1 == \"installed\" { print $2 }'"
    ];
    listFiles = [
      "dpkg-query"
      "-L"
    ];
    outdated = [
      "sh"
      "-c"
      "sudo env DEBIAN_FRONTEND=noninteractive apt-get update -qq && apt-get --simulate full-upgrade | awk '/^Inst / { sub(/^Inst /, \"\"); print }'"
    ];
    clean = aptEnv ++ [
      "apt-get"
      "clean"
    ];
  };
  aptBootstrap = [ apt.refresh ];
  aptErrors = "^(E:|W: GPG error|Package .* has no installation candidate)";
  aptRepos = kinds: {
    inherit kinds;
    format = "deb822";
    dir = "/etc/apt/sources.list.d";
    ext = "sources";
    keyDir = "/etc/apt/keyrings";
    keyFormat = "binary";
    trust = [ ];
    untrust = [ ];
  };

  rpmInstalled = [
    "rpm"
    "-qa"
    "--queryformat"
    "%{NAME}\\n"
  ];
  rpmFiles = [
    "rpm"
    "-ql"
  ];
  # The key file is imported into the RPM keyring, which both dnf and zypper
  # trust; zypper never auto-imports a key. rpmkeys --erase is rpm 6, the
  # gpg-pubkey pseudo-package the rpm 4 keyring.
  rpmRepos = kinds: {
    inherit kinds;
    format = "rpm-md";
    dir = if builtins.elem "obs" kinds then "/etc/zypp/repos.d" else "/etc/yum.repos.d";
    ext = "repo";
    keyDir = "/etc/pki/rpm-gpg";
    keyFormat = "armored";
    trust = [
      "sudo"
      "rpm"
      "--import"
      "{key}"
    ];
    untrust = [
      "sudo"
      "sh"
      "-c"
      "rpmkeys --erase \"$1\" >/dev/null 2>&1 || rpm -e --allmatches \"gpg-pubkey-$(printf %s \"$1\" | tail -c 8 | tr A-F a-f)\" >/dev/null 2>&1 || true"
      "sh"
      "{fingerprint}"
    ];
  };
in
{
  arch = {
    name = "Arch Linux";
    image = {
      x86_64-linux = "docker.io/library/archlinux:latest";
      aarch64-linux = null;
    };
    commands = {
      refresh = [
        "sudo"
        "pacman"
        "-Sy"
        "--noconfirm"
      ];
      # Arch does not support partial upgrades, so installing always
      # synchronises and upgrades the container first (-Syu). paru resolves
      # both repository and AUR names; --noconfirm also skips its PKGBUILD
      # review.
      install = [
        "paru"
        "-Syu"
        "--needed"
        "--noconfirm"
      ];
      remove = [
        "sudo"
        "pacman"
        "-Rns"
        "--noconfirm"
      ];
      upgrade = [
        "paru"
        "-Syu"
        "--noconfirm"
      ];
      search = [
        "paru"
        "-Ss"
      ];
      listExplicit = [
        "pacman"
        "-Qq"
      ];
      listFiles = [
        "pacman"
        "-Qlq"
      ];
    };
    # paru-bin is the AUR's prebuilt paru (published by paru's author for
    # x86_64 and aarch64). It installs in seconds with only base-devel and
    # git; building `paru` from source would pull a full Rust toolchain into
    # the container and take minutes. makepkg refuses to run as root, which
    # is why this runs as the container user and uses sudo only through
    # makepkg's own --syncdeps/--install.
    bootstrap = [
      [
        "sudo"
        "pacman"
        "-Syu"
        "--needed"
        "--noconfirm"
        "base-devel"
        "git"
      ]
      [
        "sh"
        "-c"
        "set -eu; command -v paru >/dev/null 2>&1 && exit 0; d=$(mktemp -d); trap 'rm -rf \"$d\"' EXIT; git clone --depth 1 https://aur.archlinux.org/paru-bin.git \"$d/paru-bin\"; cd \"$d/paru-bin\"; makepkg --syncdeps --install --needed --noconfirm"
      ]
    ];
  };

  debian = {
    name = "Debian";
    image = {
      x86_64-linux = "docker.io/library/debian:latest";
      aarch64-linux = "docker.io/library/debian:latest";
    };
    commands = apt;
    bootstrap = aptBootstrap;
  };

  ubuntu = {
    name = "Ubuntu";
    image = {
      x86_64-linux = "docker.io/library/ubuntu:latest";
      aarch64-linux = "docker.io/library/ubuntu:latest";
    };
    commands = apt;
    bootstrap = aptBootstrap;
  };

  fedora = {
    name = "Fedora";
    image = {
      x86_64-linux = "docker.io/library/fedora:latest";
      aarch64-linux = "docker.io/library/fedora:latest";
    };
    commands = {
      refresh = [
        "sudo"
        "dnf"
        "-y"
        "makecache"
      ];
      install = [
        "sudo"
        "dnf"
        "-y"
        "install"
      ];
      remove = [
        "sudo"
        "dnf"
        "-y"
        "remove"
      ];
      upgrade = [
        "sudo"
        "dnf"
        "-y"
        "upgrade"
        "--refresh"
      ];
      search = [
        "dnf"
        "search"
      ];
      listExplicit = rpmInstalled;
      listFiles = rpmFiles;
    };
    bootstrap = [
      [
        "sudo"
        "dnf"
        "-y"
        "makecache"
      ]
    ];
  };

  opensuse = {
    name = "openSUSE Tumbleweed";
    image = {
      x86_64-linux = "registry.opensuse.org/opensuse/tumbleweed:latest";
      aarch64-linux = "registry.opensuse.org/opensuse/tumbleweed:latest";
    };
    # Licences that need interactive confirmation are not accepted on the
    # user's behalf: such a package fails to install with zypper's message.
    commands = {
      refresh = [
        "sudo"
        "zypper"
        "--non-interactive"
        "refresh"
      ];
      install = [
        "sudo"
        "zypper"
        "--non-interactive"
        "install"
      ];
      remove = [
        "sudo"
        "zypper"
        "--non-interactive"
        "remove"
        "--clean-deps"
      ];
      # Tumbleweed is upgraded with dist-upgrade, never `zypper update`.
      upgrade = [
        "sudo"
        "zypper"
        "--non-interactive"
        "dist-upgrade"
      ];
      search = [
        "zypper"
        "--non-interactive"
        "search"
      ];
      listExplicit = rpmInstalled;
      listFiles = rpmFiles;
    };
    bootstrap = [
      [
        "sudo"
        "zypper"
        "--non-interactive"
        "refresh"
      ]
    ];
  };

  # apk is non-interactive unless /etc/apk/interactive exists (apk-tools 2
  # and 3), so it needs no flag.
  alpine = {
    name = "Alpine Linux";
    image = {
      x86_64-linux = "docker.io/library/alpine:latest";
      aarch64-linux = "docker.io/library/alpine:latest";
    };
    commands = {
      refresh = [
        "sudo"
        "apk"
        "update"
      ];
      install = [
        "sudo"
        "apk"
        "add"
      ];
      remove = [
        "sudo"
        "apk"
        "del"
      ];
      upgrade = [
        "sudo"
        "apk"
        "upgrade"
        "--update-cache"
      ];
      search = [
        "apk"
        "search"
      ];
      # Without arguments `apk info` prints the installed package names.
      listExplicit = [
        "apk"
        "info"
      ];
      # Quiet `apk info -L` prints bare paths relative to /.
      listFiles = [
        "sh"
        "-c"
        "apk -q info -L \"$@\" | awk 'NF { print \"/\" $0 }'"
        "sh"
      ];
    };
    bootstrap = [
      [
        "sudo"
        "apk"
        "update"
      ]
    ];
  };

  # xbps refuses transactions while xbps itself is outdated, so install and
  # upgrade update xbps first (the documented `xbps-install -u xbps`).
  void = {
    name = "Void Linux";
    image = {
      x86_64-linux = "ghcr.io/void-linux/void-glibc-full:latest";
      aarch64-linux = "ghcr.io/void-linux/void-glibc-full:latest";
    };
    commands = {
      refresh = [
        "sudo"
        "xbps-install"
        "-S"
      ];
      install = [
        "sudo"
        "sh"
        "-c"
        "xbps-install -Syu xbps && xbps-install -Sy \"$@\""
        "sh"
      ];
      remove = [
        "sudo"
        "xbps-remove"
        "-Ry"
      ];
      upgrade = [
        "sudo"
        "sh"
        "-c"
        "xbps-install -Syu xbps && xbps-install -Syu"
      ];
      search = [
        "xbps-query"
        "-Rs"
      ];
      # `xbps-query -l` prints "ii name-version_revision description".
      listExplicit = [
        "sh"
        "-c"
        "xbps-query -l | awk '$1 == \"ii\" { print $2 }' | sed 's/-[^-]*$//'"
      ];
      # Symbolic links are listed as "path -> target".
      listFiles = [
        "sh"
        "-c"
        "xbps-query -f \"$1\" | sed 's/ -> .*//'"
        "sh"
      ];
    };
    bootstrap = [
      [
        "sudo"
        "xbps-install"
        "-Syu"
        "xbps"
      ]
    ];
  };
}
