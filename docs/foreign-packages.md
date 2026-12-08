# Packages from other distributions

Nixpkgs is large, but some software exists only as an Arch (or AUR),
Debian, Ubuntu, Fedora or other distribution's package, sometimes only in a
third-party repository (an Ubuntu PPA, a Fedora COPR, an openSUSE Build
Service project, a vendor's apt or rpm repository). The `foreign-packages`
group installs such packages declaratively in containers and makes them
look like native applications: they appear in your launcher and their
commands work in your terminal.

```console
$ rot group enable foreign-packages --now
$ rot pkg search arch spotify
$ rot pkg add arch:spotify debian:htop
$ rot pkg repo add ubuntu ppa:deadsnakes/ppa
$ rot pkg add ubuntu:python3.13
$ rot pkg list
$ rot pkg remove debian:htop
```

## How it works

Each distribution runs in one [Distrobox](https://distrobox.it) container
per user, named `rot-<distro>`, made from the distribution's official image
with rootless Podman. It shares your home directory, your Wayland/X11
display, audio, and the network with the host.

The declaration (`rot.foreign.packages` and `rot.foreign.repos`: the
entries of `foreign` in `/etc/nixos/rot.json` merged with any written in
Nix) is checked when the configuration is evaluated and written to
`/etc/rot/foreign/<distro>.json` when you apply it. `rot-foreign-sync` then
brings your container in line with it, as your user:

1. creates the container on first use (downloading the image) and sets it
   up once; for Arch this installs `base-devel`, `git` and the AUR helper
   `paru` (the AUR's prebuilt `paru-bin`);
2. adds the declared third-party repositories that are missing, after
   verifying their signing keys, and removes the ones Rot added that are no
   longer declared (see below);
3. removes packages that Rot installed earlier and that are no longer
   declared. Packages you install by hand inside a container, or that were
   already there, are never removed;
4. installs the declared packages that are missing, in one transaction; if
   that fails, it installs them one at a time, so one broken package does
   not hold back the others, and reports which one failed;
5. exports each declared package's desktop entries to
   `~/.local/share/applications` (labelled with the distribution's name)
   and its commands to `~/.local/bin`, with `distrobox-export`; removing a
   package unexports them.

This happens automatically in the background, at idle priority, after you
log in and whenever the declaration changes (after `rot apply` or
`nixos-rebuild switch`). Login never waits for it and uses no network: when
nothing changed it finishes without starting a container. A run that failed
is retried at login once six hours have passed (or at once with
`rot pkg sync`). `rot pkg add`, `remove`, `repo add`, `repo remove` and
`sync` run it in the foreground, so you see the package manager's output.
One run per distribution happens at a time; a second waits for the first.

Exported commands are added to the end of `PATH`, so a command that NixOS
already provides always wins; Rot does not export a command whose name the
host system already has, and never overwrites a file in `~/.local/bin` that
it did not create. To run the container's version of such a command, use
`distrobox enter rot-<distro> -- <command>`.

## What works and what does not

Works:

- desktop applications (browsers, chat clients, editors, music players,
  proprietary apps packaged for one distribution);
- command-line tools and language toolchains;
- most AUR packages, including those that build from source (see
  [Arch Linux and the AUR](#arch-linux-and-the-aur)).

Does not work, by design:

- kernel modules, drivers and firmware (DKMS packages, `nvidia`,
  `v4l2loopback`): the container shares the host kernel, which NixOS manages;
- system services and daemons that need their own init (`systemd` units
  inside the container do not run); use the NixOS module instead
  (`services.<name>.enable`);
- anything that changes the base system: boot loader, display manager,
  desktop sessions, PAM, polkit rules, udev rules, system-wide
  configuration in `/etc` of the host;
- packages that need a licence accepted interactively (some Debian/Ubuntu
  packages through debconf, openSUSE packages with EULAs): the non-interactive
  install fails with the package manager's message. Install those by hand
  with `distrobox enter rot-<distro>`;
- Ubuntu's `firefox`, `chromium` and `thunderbird`, which are Snap
  transition packages; Snap does not run in containers.

Names must be the package's real name as `rot pkg search` shows it, not a
"provides" alias (for example Fedora's `vim-enhanced`, not `vim`); Rot
reports a name that the install command accepted but that did not end up
installed. Package groups and version constraints are not accepted.

## Distributions and architectures

| Id | Distribution | Image | x86-64 PC | Apple Silicon (ARM64) |
|---|---|---|---|---|
| `arch` | Arch Linux (+ AUR via paru) | `docker.io/library/archlinux:latest` | yes | no: Arch Linux publishes no ARM image (Arch Linux ARM is a separate project) |
| `debian` | Debian stable | `docker.io/library/debian:latest` | yes | yes |
| `ubuntu` | Ubuntu LTS | `docker.io/library/ubuntu:latest` | yes | yes |
| `fedora` | Fedora | `docker.io/library/fedora:latest` | yes | yes |
| `opensuse` | openSUSE Tumbleweed | `registry.opensuse.org/opensuse/tumbleweed:latest` | yes | yes |
| `alpine` | Alpine Linux | `docker.io/library/alpine:latest` | yes | yes |
| `void` | Void Linux (glibc) | `ghcr.io/void-linux/void-glibc-full:latest` | yes | yes |

`/etc/rot/foreign/distros.json` lists every distribution, and for those not
available on your machine the reason; declaring one of those is a
configuration error that gives the reason, and `rot pkg` refuses it the
same way.

On Apple Silicon only ARM64 packages exist in these containers (no x86-64
emulation), and the kernel uses 16K pages: a few programs built for 4K
pages fail to start (some Electron or jemalloc builds). Third-party
repositories have ARM64 packages only where their owners build them: a
PPA only for the architectures enabled on its Launchpad page, a COPR only
for the `aarch64` chroots its project has, an OBS project only for the
architectures of its repository, and vendor repositories (many proprietary
apps) often only for x86-64. Without them the repository is added but the
package has no installation candidate, and the sync says so; `rot pkg repo
check` shows which index address it tried.

| Repository kind | Distributions | x86-64 | ARM64 |
|---|---|---|---|
| `ppa:` | `ubuntu` | yes | if the PPA builds arm64 |
| `copr:` | `fedora` | yes | if the project has `aarch64` chroots |
| `obs:` | `opensuse` | yes | if the OBS repository builds aarch64 |
| `url` (signed apt, rpm or pacman repository) | `debian`, `ubuntu`, `fedora`, `opensuse`, `arch` | yes | if the vendor publishes arm64/aarch64 (`arch`: x86-64 only) |
| none | `alpine`, `void` | official repositories only | official repositories only |

## Declaring packages

`rot pkg add` and `rot pkg remove` edit `foreign.packages` in
`/etc/nixos/rot.json` and apply the result. You can edit it yourself
(`rot edit rot`):

```json
{
  "foreign": {
    "packages": {
      "arch": ["spotify", "visual-studio-code-bin"],
      "debian": ["htop"]
    }
  }
}
```

or write the lists in Nix, for example in `configuration.nix`; both are
merged:

```nix
rot.foreign.packages = {
  arch = [ "spotify" ];
  fedora = [ "toolbox" ];
};
# Only some users get them (default: every normal user):
rot.foreign.users = [ "alice" ];
```

Then `rot apply --now` (or `nixos-rebuild switch`). If `/etc/nixos` is a Git
repository, `git add rot.json` once, because Nix only sees tracked files.

## Third-party repositories

Declare a repository beside the packages that need it. `rot pkg repo add`
edits `foreign.repos` in rot.json and applies it; a repository is added to
the container together with the first package declared for that
distribution.

```console
$ rot pkg repo add ubuntu ppa:deadsnakes/ppa
$ rot pkg repo add fedora copr:atim/starship
$ rot pkg repo add opensuse obs:home:user:project/openSUSE_Tumbleweed
$ rot pkg repo add debian https://packages.microsoft.com/repos/code \
    --name vscode --suite stable \
    --key https://packages.microsoft.com/keys/microsoft.asc \
    --fingerprint BC528686B50D79E339D3721CEB3E94ADBE1229CF
$ rot pkg repo remove ubuntu ppa:deadsnakes/ppa
```

The same in rot.json, or in Nix as `rot.foreign.repos`:

```json
{
  "foreign": {
    "repos": {
      "ubuntu": ["ppa:deadsnakes/ppa"],
      "fedora": ["copr:atim/starship"],
      "debian": [
        {
          "name": "vscode",
          "url": "https://packages.microsoft.com/repos/code",
          "suites": ["stable"],
          "key": "https://packages.microsoft.com/keys/microsoft.asc",
          "fingerprint": "BC528686B50D79E339D3721CEB3E94ADBE1229CF"
        }
      ]
    }
  }
}
```

| Kind | Written | For | Added as |
|---|---|---|---|
| PPA | `ppa:<owner>/<name>` | `ubuntu` | deb822 `/etc/apt/sources.list.d/rot-ppa-<owner>-<name>.sources` for the container's release |
| COPR | `copr:<owner>/<project>`, `copr:@<group>/<project>` | `fedora` | `/etc/yum.repos.d/rot-copr-….repo`, with the address and key from the project's `.repo` for the container's Fedora release |
| OBS | `obs:<project>/<repository>` | `opensuse` | `/etc/zypp/repos.d/rot-obs-….repo` for `download.opensuse.org/repositories/<project>/<repository>/` |
| signed repository | `url`, `key`, `fingerprint`, `name` (and `suites`, `components` for apt) | `debian`, `ubuntu`, `fedora`, `opensuse`, `arch` | deb822 `.sources`, rpm `.repo`, or a pacman `[name]` section included from `/etc/pacman.d/rot/` |

Fields of the object form: `name` (default derived from the source;
letters, digits and `._+-`; on Arch the database name), exactly one of
`ppa`, `copr`, `obs` or `url`, `key` (https only), `fingerprint` (the full
40 or 64 hexadecimal digits; spaces allowed), and for apt `suites` (for
example `["stable"]`, or `["{codename}"]` for the container's release) and
`components` (default `["main"]`; `[]` for a flat repository). A `url`
repository needs `name`, `key` and `fingerprint`. A PPA, COPR or OBS entry
may also carry `name` and `fingerprint`. Alpine and Void take packages from
their official repositories only (Alpine signs repositories with RSA keys
that its tools trust by file name, Void asks to trust keys interactively),
so they accept no repositories.

Every mistake is reported when the configuration is evaluated, naming the
distribution and the entry: a PPA declared for Fedora, a key over plain
HTTP, a fingerprint that is too short, two repositories with the same name.

### Trust

Rot never uses `apt-key`, `trusted=yes`, `gpgcheck=0` or a global keyring:

- The key is fetched on the host over HTTPS only, and checked in a
  throwaway GnuPG home: it must contain the expected primary key, not
  expired or revoked; only that key is kept.
- The expected fingerprint is the one you declared; else, for a PPA, the one
  Launchpad publishes for it (fetched over HTTPS); else the one trusted the
  first time the repository was added. Without any of these, the key file
  must hold exactly one key.
- apt repositories get their own keyring, `/etc/apt/keyrings/rot-<name>.gpg`,
  named in the `.sources` file's `Signed-By`, so the key signs that
  repository and nothing else. rpm repositories name their key in `gpgkey`
  with `gpgcheck=1`, and the key is imported into the container's rpm
  database. On Arch the key is added to pacman's keyring and locally
  signed.
- A repository whose key changes is refused (the old key stays in use)
  until you declare the new fingerprint; then the old key is removed unless
  another repository uses it.
- Before anything is installed from a newly added repository, Rot checks
  that its index answers, so a wrong suite or a missing architecture is
  reported against the repository, not as a missing package.

Rot only removes repository files and keys it added (named `rot-<name>`).
A repository file you created by hand is never touched, and Rot refuses to
overwrite one with the same name.

`rot pkg repo check [D]` fetches every declared repository's key and
index again and reports each as ok or with the problem, changing nothing.
`rot doctor` stays offline and only points to it.

## Arch Linux and the AUR

Repository packages and AUR packages are declared the same way
(`rot pkg add arch:visual-studio-code-bin`); paru finds each where it is.
The policy is chosen so background runs never stop at a question:

- install: `sudo pacman -Syu --noconfirm`, then
  `paru -S --needed --noconfirm --skipreview`. Arch does not support partial
  upgrades, so installing upgrades the repository packages first. Already
  installed AUR packages are not rebuilt by a sync.
- upgrade (`rot pkg upgrade arch`): `paru -Syu --noconfirm --skipreview`,
  which also rebuilds AUR packages that have new versions.
- **Review.** Declaring an AUR package is the decision to trust its
  maintainer: PKGBUILDs are not shown during installs. `rot pkg review arch
  <pkg>` shows the PKGBUILD of a package not built yet, or the AUR commits
  and the diff of its build files since the version built here; run it
  before `rot pkg add` and before `rot pkg upgrade arch`.
- paru keeps each AUR package's Git clone in `~/.cache/paru/clone/`, which
  is your home directory, shared with the container: rebuilds reuse it and
  it survives recreating the container. `rot pkg clean arch` deletes the
  downloaded packages and build directories but keeps the clones, so
  reviews keep working.
- A failed build is reported with the package's name, the failing step
  (makepkg's `==> ERROR:` line), the last lines of output and the path of
  the full log.

Other pacman repositories (`url` with `name`, `key` and `fingerprint`; the
address may use `$arch` and `$repo`) are added as `[name]` sections; Rot
includes `/etc/pacman.d/rot/*.conf` from the container's `pacman.conf`.

## Older releases

Releases before rot.json read the lists from `/etc/nixos/foreign.json`.
That file is no longer read (`rot doctor` warns while it exists): add its
packages again with `rot pkg add`, then delete it.

## Commands

| Command | What it does |
|---|---|
| `rot pkg add D:N... [--dry-run]` | Declares packages, applies, then syncs in the foreground. |
| `rot pkg remove D:N... [--dry-run]` | Removes them from the declaration, applies, then syncs. |
| `rot pkg repo add D SOURCE [options] [--dry-run]` | Declares a repository (see above), applies, then syncs. |
| `rot pkg repo remove D NAME\|SOURCE [--dry-run]` | Removes it, applies, then syncs (removing its file and key). |
| `rot pkg repo check [D]` | Checks every declared repository's key and index over the network. |
| `rot pkg list` | Declared packages and repositories and, for you, each container's state and trusted keys. |
| `rot pkg search D TERM` | Searches distribution `D` (repositories, and the AUR for `arch`). |
| `rot pkg sync [D]` | Reconciles now, in the foreground; also re-checks repository keys, re-reads every package's files and repairs missing launchers. |
| `rot pkg upgrade [D] [--dry-run]` | Upgrades everything inside the container(s); `--dry-run` lists the pending upgrades. |
| `rot pkg review arch PKG` | Shows an AUR package's build files, or what changed since the version built here. |
| `rot pkg clean [D] [--dry-run]` | Deletes downloaded packages and build files inside existing containers. |
| `rot doctor` | Reports containers that are missing, failed syncs with their error, repositories not added yet, and launchers that are missing or left over. |
| `distrobox enter rot-D` | A shell inside the container. |

`--dry-run` changes nothing; for `add`, `remove` and `repo` it shows the
change to rot.json and what applying it would do. `rot pkg` refuses a
distribution that is not available on this machine, and a repository kind
the distribution does not take, with the reason.

Without `rot`: after editing the declaration and switching, run
`rot-foreign-sync <distro>`. `--create` also creates and sets up the
container when nothing is declared for it yet (for searching), `--upgrade`
upgrades, `--check-repos` checks the repositories, `--clean` cleans, and
`--purge` removes the container (see below).

## Stability and updates

Rot pins nothing inside the containers. The images use moving tags
(`latest`); the image is only used when a container is first created. After
that, nothing changes in a container unless you ask: `rot update` and Rot
releases never touch it, and a sync only installs or removes what the
declaration changed. Two exceptions follow the distribution's own rules:
on Arch, installing a package first upgrades the whole container
(`paru -Syu`), because Arch does not support partial upgrades; on Void,
installing first updates `xbps` itself when it is outdated.

`rot pkg upgrade` upgrades a container to the distribution's current
packages. A container stays on the release it was created with (Debian
stable, Ubuntu LTS); to move to a new release, remove the container (below)
and sync, which recreates it from the current image and reinstalls the
declared packages.

## Where things live

| Path | Contents |
|---|---|
| `/etc/nixos/rot.json` (`foreign.packages`, `foreign.repos`) | the declaration that `rot pkg` edits |
| `/etc/rot/foreign/distros.json` | every distribution, its commands and repository support, or why it is unavailable here |
| `/etc/rot/foreign/<distro>.json` | the declared packages, repositories and users for one distribution |
| `~/.local/state/rot/foreign/<distro>.json` | your sync state: packages Rot installed (`managed`), repositories it added and their trusted keys, exported files, last sync, last error |
| `~/.local/state/rot/foreign/<distro>.log` | the package managers' output of the last run that changed something |
| `~/.local/state/rot/foreign/<distro>/` | the verified keys and repository definitions Rot installed |
| `~/.local/share/containers/` | Podman's images and container file systems |
| `~/.local/share/applications/rot-<distro>-*.desktop` | exported launcher entries |
| `~/.local/bin/` | exported commands |
| `~/.cache/paru/` | AUR build files (Arch) |

Background runs also log to the journal:
`journalctl --user -u rot-foreign@<distro>`.

## Disk space

Each distribution costs its image plus what you install into it: a few
hundred megabytes for the base system and Distrobox's integration
packages, more for Arch's `base-devel` and for desktop applications with
their own copies of libraries. Use
the distributions you need; `podman system df` shows the usage, and
`rot pkg clean` deletes the package caches and AUR build files inside the
containers.

## Removing

To remove packages or repositories, remove them from the declaration
(`rot pkg remove`, `rot pkg repo remove`).

To remove a whole distribution for your user, first remove its packages
from the declaration and apply, then:

```console
$ rot-foreign-sync --purge arch
```

which deletes the container, its exported launchers and commands, and your
sync state. `distrobox rm rot-arch` alone also deletes the container and its
launchers; the next sync then notices that the container is gone. If the
distribution is still declared, the next sync creates a fresh container.

After disabling the group, existing containers stay on disk but are no
longer managed and their launchers stop working (Distrobox is no longer
installed, unless the `containers` group is on). Purge each distribution
before disabling the group, or remove the leftovers with
`podman rm -f rot-<distro>` and by deleting
`~/.local/share/applications/rot-<distro>-*.desktop` and the matching
launchers in `~/.local/bin`. `podman image prune` frees unused images.
