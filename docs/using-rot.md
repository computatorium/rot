# Using Rot

Rot is ordinary NixOS. Your machine's configuration is a small flake in
`/etc/nixos`; the `rot` command is a thin, optional helper around the native
tools (`nix`, `nixos-rebuild`). Everything it does can also be done by hand.

```
/etc/nixos/
  flake.nix                   inputs and nixosConfigurations.<host>
  configuration.nix           your settings: users, locale, packages, services
  rot.json                    your Rot choices: desktop, groups, appearance, programs
  rot.nix                     Rot options you write in Nix (optional)
  hardware-configuration.nix  hardware scan and file systems
  flake.lock                  exact revisions of Rot and Nixpkgs
```

Three systems matter, and `rot status` shows all three:

| Name | Path | Meaning |
|---|---|---|
| booted | `/run/booted-system` | what the machine started with (kernel, initrd) |
| active | `/run/current-system` | the userspace running now |
| next boot | `/nix/var/nix/profiles/system` | the generation the boot menu starts by default |

Rot changes the **next boot** by default. `--now` also activates the change
in the running system, and `--dry-run` shows what a change would do without
doing it.

Run `rot` on its own for a one-line status and the most common commands;
`rot help <command>` explains each one.

## Installing a program

```console
$ rot search ripgrep                 # attribute name, version, description
$ rot install ripgrep kdePackages.kate
$ rot install inkscape --now         # switch to it at once
$ rot list packages                  # what `rot install` added
$ rot remove kdePackages.kate
```

`rot search` searches the Nixpkgs revision your system is built from, so
what it finds is what `rot install` installs. It works offline once the
search index is cached; the first search takes about a minute.

`rot install` checks each name against your system's Nixpkgs before it
changes anything, then adds it to `packages` in `/etc/nixos/rot.json`,
builds, and makes the result the next-boot default (`--now` switches as
well, `--no-apply` only edits the file). A name that does not exist, or a
package that is broken or not available for your platform, is refused with
the reason. A package with a non-free license is refused with the line to
add to `configuration.nix`, for example
`nixpkgs.config.allowUnfreePackages = [ "spotify" ];`; then run
`rot install` again. `rot list packages` marks with `*` the packages that
are not built yet.

The packages are installed for every user, exactly as if they were listed in
`environment.systemPackages`, and packages you list there yourself work as
before:

```nix
environment.systemPackages = with pkgs; [ ripgrep inkscape ];
```

Flatpak and AppImage support are available as groups (below); applications
installed that way are updated through their own tools.

### Trying a program without installing it

```console
$ nix shell nixpkgs#ripgrep        # a shell with ripgrep on PATH
$ nix run nixpkgs#cowsay -- hello  # run once
```

`nixpkgs` refers to the same Nixpkgs revision as your system, so this
usually downloads only the program itself. Nothing is installed; `rot clean`
removes the download later.

## Updating

Rot updates itself: once a day it downloads and builds the newest release
in the background, at the lowest priority, and tells you when it is ready
for the next restart. It never switches the running system, and a new
system that does not finish booting falls back to the previous one.

```console
$ rot update --dry-run    # what an update brings: versions, changelog, downloads
$ rot update              # update now; the next boot uses it
$ rot update --now        # ... and switch to it right away
$ rot set updates off     # update only by hand (`rot set update-schedule weekly`)
```

`rot update` shows the new Rot version and Nixpkgs date, the changelog
since your version and the package changes. It changes only the Rot input
of `flake.lock` (Nixpkgs follows it), keeps a backup of the lockfile, and
restores it if the build fails. [updating.md](updating.md) has the details:
when automatic updates wait, their settings, and how to see what they did.

## Rolling back

```console
$ rot generations
$ rot rollback            # the generation before the next-boot default
$ rot rollback 40 --now   # a specific generation, activated now
$ rot rollback --dry-run  # the package changes it would make
```

Rollback selects an earlier system; it never edits `/etc/nixos`. Afterwards
Rot compares the chosen generation's recorded source with `/etc/nixos`. If
they differ, your edits are kept, and the next `rot apply` builds them again;
to return to the old configuration, copy the files from the generation's
`rot/host-source` directory shown in the message.

Rolling back to the immediately previous generation uses
`nixos-rebuild --rollback`. Any other generation is staged by its exact
store path, which records it once more as the newest generation; the
generation you rolled away from stays available.

A rollback does not restore personal data, firmware, or every boot
component: files in your home directory, the boot loader itself and firmware
updates stay as they are. You can also pick an older generation directly in
the boot menu for a single boot.

## Cleaning up

Old generations keep their packages on disk until you remove them:

```console
$ rot clean --dry-run           # what would go, and how much space is unused
$ rot clean                     # generations older than 30 days
$ rot clean --older-than 7d
$ rot clean --keep 5            # all but the newest five
```

`rot clean` deletes old system generations, older results of `rot build`
(`~/.local/state/rot/gcroots`, the newest is kept), and then every store
path that nothing refers to any more, including programs fetched with
`nix shell`. It optimises the store, refreshes the boot menu and reports
the space it freed. The booted, active and next-boot generations are never
deleted, and with an age the generation that was in use at that time is
kept too, so you can always return to it. Deleted generations can no longer
be rolled back to. Lockfile backups in `/var/lib/rot/lock-backups` are small
and pruned automatically. `rot doctor` warns when free space runs low.

## Changing the configuration

Rot's own choices are settings with commands; everything else is NixOS
configuration you edit:

```console
$ rot get                       # the settings and where they stand
$ rot set desktop plasma        # build, then prepare it for the next boot
$ rot set mode light --now      # build, then switch now as well
$ rot set desktop gnome --dry-run
$ rot group enable office gaming
$ rot edit                      # configuration.nix
$ rot apply --dry-run           # what your edits would change
$ rot apply                     # build edits, then prepare the next boot
$ rot apply --now               # build, then switch now as well
```

A build never changes the running system. If it fails, nothing was changed:
fix the file the error points to and run the command again, or, when the
error comes from a new release after `rot update`, keep the current system
and update again later.

`--dry-run` works for every command that changes the system: `apply`,
`update`, `rollback`, `set`, `unset`, `group enable|disable|reset`,
`install`, `remove`, `theme set|font`, `pkg add|remove`, `pkg repo
add|remove` and `clean`. It shows the change to
`rot.json` as a diff, evaluates the result, and lists what would be built or
downloaded, or the package changes against the running system when the
result is already built. It changes nothing and needs no root.

### Settings (`rot.json`)

`/etc/nixos/rot.json` holds the choices you made, and only those:

```json
{
  "desktop": "plasma",
  "appearance": { "mode": "light" },
  "groups": { "office": { "enable": true } }
}
```

Anything not listed follows Rot's defaults for the chosen desktop. The keys
are the paths of the `rot` options (`hardware.machine` is
`rot.hardware.machine`), so `rot option rot.hardware.machine` explains each
one. The commands edit the file for you:

| Setting | Values | Default |
|---|---|---|
| `desktop` | `rot list desktops` | `sway` |
| `theme` | `rot list themes` (those the desktop offers) | the desktop's default |
| `palette` | `rot theme list` | `rot-minimal` |
| `accent` | `palette`, a named accent (`rot theme list`) or `#rrggbb` | `palette` |
| `mode` | `dark`, `light` | `dark` |
| `font`, `mono-font`, `serif-font`, `emoji-font` | `rot theme fonts` | the desktop's own fonts |
| `font-size` | points, 6 to 24 | the desktop's native size |
| `font-coverage` | `auto`, `basic`, `full` | `auto` |
| `splash` | `on`, `off` | `on` |
| `machine` | `rot list machines` | none |
| `nvidia` | `none`, `open`, `proprietary` (x86-64 only) | `none` |
| `laptop` | `on`, `off` | the machine profile's, else `off` |
| `updates` | `on`, `off` | `on` |
| `update-schedule` | `daily`, `weekly` | `daily` |

`packages` (`rot install`, see above) and `foreign` (`rot pkg add`, see
below) hold the programs you added.

`rot set` and `rot unset` check the value against the running system
(desktops and groups available on this architecture, themes the desktop
offers, machine profiles for this platform) before they write anything.
Then they build and prepare the next boot, like `rot apply`; `--now`
switches immediately as well, and `--no-apply` only edits the file, so
several changes can be built together with one `rot apply`. If the build
fails or you press Ctrl-C, the previous `rot.json` is put back and the
system is unchanged. The build is also checked: if the new system does not
follow the file (for example because a `.nix` file forces another value),
the change is undone and Rot says why.

You can edit the file by hand with `rot edit rot`; Rot checks it when you
save, and the build checks it again. Setting a value both in `rot.json` and
in a `.nix` file is a conflict that the build reports, so keep each setting
in one place. `rot.nix` is for Rot options that `rot.json` does not hold,
such as `rot.hardware.internalDisplay`. If `/etc/nixos` is a Git
repository, Nix only sees tracked files: `git add rot.json` once; the
commands stop and say so when it is untracked.

### Any other option

`rot option` answers "what is this option, what is it set to, and where?"
for every NixOS option of your host:

```console
$ rot option services.openssh.enable
$ rot option rot.groups.office.enable
$ rot option 'fileSystems."/boot".device'
```

It evaluates your configuration, offline unless an input is not downloaded
yet, and needs no root. Naming a set of options (`rot option
services.openssh`) lists the options in it. Options themselves go in
`configuration.nix`; `man configuration.nix` and search.nixos.org list them
all.

Every generation built by `rot` records the exact host flake source it was
built from (`<generation>/rot/host-source`, including `flake.lock`). That is
how `rot status` can tell you which files you have changed since.

### Application groups

```console
$ rot group list                    # every group, on or off, and why
$ rot group enable development
$ rot group disable gaming
$ rot group reset gaming            # back to the desktop's default
```

Each desktop turns a set of groups on by default (lean window managers
fewer, full desktops more). `rot group list` marks each group as
`default`, `explicit` (your choice in `rot.json`), `set in Nix`, or not
applicable (for example a graphical group with the console profile, or
`x86-translation` on a PC), and `*` where the next `rot apply` changes it.
Explicit choices stay when you change the desktop; choices that no longer
apply are dropped and reported. In Nix the same is
`rot.groups.<id>.enable = true;`.

Groups: `web`, `files`, `viewers`, `media`, `office`, `desktop-tools`,
`print-scan`, `development`, `containers`, `virtual-machines`, `gaming`,
`x86-translation`, `flatpak`, `appimage`, `creative`, `communications`,
`appearance-extras`, `foreign-packages`.

### Packages from other distributions

Software that Nixpkgs does not have can come from another distribution's
repositories, the AUR included. Enable the group once:

```console
$ rot group enable foreign-packages --now
```

Packages are named `<distro>:<name>`:

```console
$ rot pkg search arch spotify        # repositories and the AUR
$ rot pkg add arch:spotify debian:htop
$ rot pkg list
$ rot pkg remove debian:htop
```

Each distribution runs in one Distrobox container per user, `rot-<distro>`,
sharing your home directory. Rot installs the declared packages there and
exports their desktop entries to your launcher and their commands to
`~/.local/bin`. It only ever removes packages it installed itself.

The list is configuration like everything else: `rot pkg add` and
`rot pkg remove` edit `foreign.packages` in `/etc/nixos/rot.json`, build and
switch to the result (as `rot apply --now` does), then update your
containers in the foreground. If the build fails or you press Ctrl-C, the
previous `rot.json` is restored. Lists written in Nix
(`rot.foreign.packages.arch = [ "spotify" ];`) are merged with the file.

| Command | What it does |
|---|---|
| `rot pkg add D:N...` / `remove D:N...` | Declares or removes packages, builds, switches and updates your containers. |
| `rot pkg list` | The declared packages and, for you, each container's last sync and errors. |
| `rot pkg search D TERM` | Searches distribution D (creates its container first if needed). |
| `rot pkg sync [D]` | Brings your containers in line with the declaration now. This also happens in the background after login and whenever the declaration changes. |
| `rot pkg upgrade [D]` | Upgrades everything inside your containers. Rot's own updates do not touch them. |

Distributions: `arch` (x86_64 only, with the AUR through paru), `debian`,
`ubuntu`, `fedora`, `opensuse`, `alpine`, `void`; `rot pkg search` names
the ones available on your machine. Container images come from each
distribution's official registry. Containers are ordinary Podman
containers: `distrobox enter rot-arch` gives you a shell inside.

## Checking the system

```console
$ rot doctor
Host configuration
  PASS  flake.lock        rot → github:… 1a2b3c4d5e6f (2026-12-01)
  FAIL  evaluation        Failed assertions:
                          - rot.foreign.packages: …
        hint: fix the problem in /etc/nixos, then `rot apply`; …
...
41 passed, 2 warnings, 1 failure
```

`rot doctor` checks the release metadata, that the platform and
architecture match the hardware, UEFI boot, the host flake and the age of
its lockfile, whether the configuration evaluates (including NixOS
assertion messages), whether `/etc/nixos` has changes that are not applied
yet, a pending reboot, failed system and user services, free space on `/`,
`/nix` and the EFI system partition, the number of generations, the Nix
daemon, on Apple Silicon the m1n1 payload and firmware on the ESP, your
appearance settings, and the containers of `rot pkg`. Every warning and
failure comes with a hint.

It never changes anything, takes no lock, needs no root and uses no
network; the evaluation runs offline and `--quick` skips it. Checks that
need root (the Apple Silicon boot files) are skipped with a hint; run
`sudo rot doctor` for those, and without `sudo` for your own session.
`--json` prints `{ "checks": [{ "area", "name", "status", "detail",
"hint" }], "summary": {...} }`. The exit status is 1 when any check fails.

## Appearance

Two commands, for two different things:

```console
$ rot theme toggle                    # your own session, now
$ rot set mode light                  # the system default
$ rot set theme native                # the desktop's own look
$ rot theme list --mode light         # palettes and named accents
$ rot theme set gruvbox-hard --accent teal
$ rot theme fonts monospace           # the fonts of each role
$ rot theme font monospace fira-code
$ rot theme font size 11
```

`rot theme light|dark|toggle` switches only your session. The choice is
saved in `~/.config/rot/appearance.conf` (`mode=dark` or `mode=light`) and
applied at once by the desktop's own mechanism; it needs no root and no
rebuild, and other users are unaffected.

`rot set mode` changes the system default in `rot.json`: the mode of new
sessions without a choice of their own, the login screen and the boot
splash. It is a configuration change, built for the next boot (`--now` to
switch). `rot set theme` changes the appearance preset the same way;
`rot list themes` shows what the desktop offers. The console profile has no
switchable appearance.

`rot theme set` chooses the palette, and with `--accent` and `--mode` the
accent and system mode, in one build; a palette with only one variant also
sets the mode. `rot theme font ROLE ID` (`ui`, `monospace`, `serif`,
`emoji`) and `rot theme font size POINTS` choose fonts from Rot's catalog;
`rot unset font` (or `mono-font`, `serif-font`, `emoji-font`, `font-size`)
returns to the desktop's default. `rot theme show` prints what is in effect.
[theming.md](theming.md) and [fonts.md](fonts.md) have the details.

## Command reference

| Command | What it does |
|---|---|
| `rot` | A status line and the most common commands. |
| `rot status` | Release, host, booted/active/next-boot systems, lockfile age, automatic updates (ready, last check, waiting, failed), and whether `/etc/nixos` differs from the source of the next-boot generation. Reads local files only. |
| `rot search TERM...` | Searches your system's Nixpkgs: attribute name, version, description. |
| `rot install NAME...` / `rot remove NAME...` | Adds Nixpkgs packages to `rot.json` or removes them, checks the names, builds and prepares the next boot. |
| `rot list packages\|desktops\|themes\|machines` | What `rot install` added, or the choices for `rot set`, marking the configured one. |
| `rot get [SETTING]` | Shows each setting in `rot.json` next to its value in the active (and, if different, next-boot) system, and whether `rot.json` has changes that are not built yet. |
| `rot set SETTING VALUE` / `rot unset SETTING` | Changes `desktop`, `theme`, `palette`, `accent`, `mode`, `font`, `mono-font`, `serif-font`, `emoji-font`, `font-size`, `font-coverage`, `splash`, `machine`, `nvidia`, `laptop`, `updates` or `update-schedule` in `rot.json` (or returns it to the default), checks the value, builds and prepares the next boot. |
| `rot group list\|enable\|disable\|reset` | Lists the application groups with their state and its origin, or turns groups on, off, or back to the desktop's default; builds and prepares the next boot. |
| `rot option NAME` | Explains any NixOS option of this host: type, current value, default, example, where it is declared and where it is set. Offline unless an input is not downloaded yet. |
| `rot edit [FILE]` | Opens `configuration.nix` (or `rot` for `rot.json`, `rot.nix`, `hardware`, `flake`, or any path inside the host flake) in `$VISUAL`/`$EDITOR` (default `nano`). Root-owned files are edited with `sudo -e`, so the editor itself never runs as root. A saved `rot.json` is checked at once. |
| `rot build [--diff]` | Builds the host system from the locked flake without activating it. Prints the result path; `--diff` lists package changes against the active system. |
| `rot apply` | Builds your edits of `/etc/nixos` and makes them the next-boot default. |
| `rot update [--verbose]` | Updates only the Rot input in `flake.lock`, shows the versions, the changelog and the package changes, builds, and prepares the result for the next boot. Automatic updates do the same in the background ([updating.md](updating.md)). |
| `rot generations` | Lists retained system generations and marks the booted, active and next-boot ones. |
| `rot rollback [N]` | Makes generation N (default: the one before the next-boot default) the next-boot default. |
| `rot clean [--older-than Nd] [--keep N]` | Deletes old generations and unused store paths and reports the space freed. |
| `rot theme light\|dark\|toggle` | Switches your session between light and dark. No root, no rebuild. |
| `rot theme show\|list\|search` | Shows the appearance in effect, or lists and searches the palettes and named accents. |
| `rot theme set PALETTE [--accent A] [--mode M]` | Chooses the system palette, accent and mode; builds and prepares the next boot. |
| `rot theme fonts [ROLE]` / `rot theme font ROLE ID\|size N` | Lists the catalog's fonts, or chooses one; builds and prepares the next boot. |
| `rot pkg add\|remove\|list\|search\|sync\|upgrade\|review\|clean\|repo` | Packages from other distributions in managed containers ([foreign-packages.md](foreign-packages.md)). |
| `rot doctor [--quick] [--json]` | Checks the configuration and the running system and says how to fix what it finds. |
| `rot mcp` | Serves the Model Context Protocol on standard input and output for AI agents ([agents.md](agents.md)). |
| `rot agents list\|setup [ID...]` | Shows, or sets up for your account, the AI agents and editors of the `ai-tools` and `editors` groups. |
| `rot uninstall` | Explains how to remove Rot: from the other system or a live USB ([uninstall.md](uninstall.md)). |
| `rot completions bash\|zsh\|fish` | Prints a completion script (already installed system-wide). |

Commands that build take `--now` (switch at once as well) and `--dry-run`
(show, change nothing); `set`, `unset`, `group`, `install`/`remove` and
`theme set|font` also take `--no-apply` (edit `rot.json` only). `--flake
DIR` and `--host NAME` select another host flake or attribute, for
maintenance. Exit status: 0 success, 1 failure, 2 invalid usage, 130
interrupted. Progress goes to standard error, prefixed with `rot:`.

Commands that change the system (`apply`, `update`, `rollback`, `set`,
`unset`, `group enable|disable|reset`, `install`, `remove`, `theme
set|font`, `pkg add|remove`, `pkg repo add|remove`, `clean`) hold
`/run/lock/rot.lock`, so only one runs at a time; a `--dry-run` takes no
lock. They ask for your password through `sudo` only for the steps that
need root. Ctrl-C stops the running step.

## Without Rot

Nothing depends on the `rot` command. The native equivalents are:

| Rot | Native |
|---|---|
| `rot build` | `nix build /etc/nixos#nixosConfigurations.<host>.config.system.build.toplevel` |
| `rot apply` | `sudo nixos-rebuild boot --flake /etc/nixos` |
| `rot apply --now` | `sudo nixos-rebuild switch --flake /etc/nixos` |
| `rot set desktop plasma` | edit `"desktop"` in `/etc/nixos/rot.json`, then `sudo nixos-rebuild boot --flake /etc/nixos` |
| `rot option NAME` | `nixos-option --flake /etc/nixos#<host> NAME` |
| `rot generations` | `nixos-rebuild list-generations` |
| `rot rollback` | `sudo nixos-rebuild boot --rollback` |
| `rot search TERM` | `nix search nixpkgs TERM` |
| `rot install NAME` | add `pkgs.NAME` to `environment.systemPackages` in `configuration.nix`, then `sudo nixos-rebuild boot --flake /etc/nixos` |
| `rot clean` | `sudo nix-collect-garbage --delete-older-than 30d`, then `sudo nixos-rebuild boot --flake /etc/nixos` |
| `rot apply --dry-run` | `nixos-rebuild dry-build --flake /etc/nixos` |
