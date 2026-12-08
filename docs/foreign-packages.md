# Packages from other distributions

Nixpkgs is large, but some software exists only as an Arch (or AUR),
Debian, Fedora or other distribution's package. The `foreign-packages` group
installs such packages declaratively in containers and makes them look like
native applications: they appear in your launcher and their commands work
in your terminal.

```console
$ rot group enable foreign-packages --now
$ rot pkg search arch spotify
$ rot pkg add arch:spotify debian:htop
$ rot pkg list
$ rot pkg remove debian:htop
```

## How it works

Each distribution runs in one [Distrobox](https://distrobox.it) container
per user, named `rot-<distro>`, made from the distribution's official image
with rootless Podman. It shares your home directory, your Wayland/X11
display, audio, and the network with the host.

The declaration (`rot.foreign.packages`: the lists in `foreign.packages` of
`/etc/nixos/rot.json` merged with any written in Nix) is written to `/etc/rot/foreign/<distro>.json` when you apply the
configuration. `rot-foreign-sync` then brings your container in line with
it, as your user:

1. creates the container on first use (downloading the image) and sets it
   up once; for Arch this installs `base-devel`, `git` and the AUR helper
   `paru` (the AUR's prebuilt `paru-bin`);
2. installs the declared packages that are missing, in one transaction;
3. removes packages that Rot installed earlier and that are no longer
   declared. Packages you install by hand inside a container, or that were
   already there, are never removed;
4. exports each declared package's desktop entries to
   `~/.local/share/applications` (labelled with the distribution's name)
   and its commands to `~/.local/bin`.

This happens automatically in the background, at idle priority, after you
log in and whenever the declaration changes (after `rot apply` or
`nixos-rebuild switch`). Login never waits for it: when nothing changed it
finishes without starting a container. `rot pkg add`, `remove` and `sync`
run it in the foreground, so you see the package manager's output.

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
- most AUR packages, including those that build from source. Rot passes
  `--noconfirm`, so PKGBUILDs are **not** shown for review: adding an AUR
  package means trusting its maintainer, as with any AUR helper set to
  skip review. Read the PKGBUILD on aur.archlinux.org first if in doubt.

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

`/etc/rot/foreign/distros.json` lists the ones available on your machine;
naming another one is a configuration error with a clear message.

On Apple Silicon only ARM64 packages exist in these containers (no x86-64
emulation), and the kernel uses 16K pages: a few programs built for 4K
pages fail to start (some Electron or jemalloc builds). AUR packages must
list `aarch64` in their PKGBUILD.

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

Releases before rot.json read the lists from `/etc/nixos/foreign.json`.
That file is no longer read (`rot doctor` warns while it exists): add its
packages again with `rot pkg add`, then delete it.

## Commands

| Command | What it does |
|---|---|
| `rot pkg add D:N...` | Declares packages, applies, then syncs in the foreground. |
| `rot pkg remove D:N...` | Removes them from the declaration, applies, then syncs. |
| `rot pkg list` | Declared packages and, for you, each container's state. |
| `rot pkg search D TERM` | Searches distribution `D` (repositories, and the AUR for `arch`). |
| `rot pkg sync [D]` | Reconciles now, in the foreground; also re-reads every package's files and repairs missing launchers. |
| `rot pkg upgrade [D]` | Upgrades everything inside the container(s). |
| `rot doctor` | Reports containers that are missing or whose last sync failed. |
| `distrobox enter rot-D` | A shell inside the container. |

Without `rot`: after editing the declaration and switching, run
`rot-foreign-sync <distro>`; `rot-foreign-sync --create <distro>` also
creates and sets up the container when nothing is declared for it yet (for
searching), and `rot-foreign-sync --purge <distro>` removes it (see below).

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
| `/etc/nixos/rot.json` (`foreign.packages`) | the declaration that `rot pkg` edits |
| `/etc/rot/foreign/distros.json` | the distributions available here and their commands |
| `/etc/rot/foreign/<distro>.json` | the declared packages and users for one distribution |
| `~/.local/state/rot/foreign/<distro>.json` | your sync state: packages Rot installed (`managed`), exported files, last sync, last error |
| `~/.local/share/containers/` | Podman's images and container file systems |
| `~/.local/share/applications/rot-<distro>-*.desktop` | exported launcher entries |
| `~/.local/bin/` | exported commands |
| `~/.cache/paru/` | AUR build files (Arch) |

Background runs log to the journal:
`journalctl --user -u rot-foreign@<distro>`.

## Disk space

Each distribution costs its image plus what you install into it: a few
hundred megabytes for the base system and Distrobox's integration
packages, more for Arch's `base-devel` and for desktop applications with
their own copies of libraries. Use
the distributions you need; `podman system df` shows the usage.

## Removing

To remove packages, remove them from the declaration (`rot pkg remove`).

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
