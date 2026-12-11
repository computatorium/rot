# Updating Rot

A Rot update moves your machine to a newer Rot release and, with it, the
Nixpkgs revision that release was built and tested with. Your own files in
`/etc/nixos` stay as they are; only the Rot entry in `flake.lock` changes.
An update never changes the running system unless you ask: it becomes the
default for the next boot, and the previous system stays in the boot menu.

## Automatic updates

They are on by default. Once a day (or a week), at a random time within an
hour, `rot-update.timer` runs `rot update --auto`, which does what
`rot update` does, in the background:

1. Locks the newest revision of the Rot release your machine follows (the
   `rot.url` line of `/etc/nixos/flake.nix`; the installer writes the
   release line you installed from).
2. Builds the new system at the lowest CPU and disk priority, so it never
   makes the desktop stutter.
3. Makes it the default for the next boot. The running system is never
   switched.
4. Tells you: a notification "Rot 0.2.0 is ready", with the release's
   headline, and "Restart to use it".

Restarting starts the new system. If it cannot finish booting, the boot
loader starts the previous one by itself on the next try (boot counting),
and `rot doctor` reports it.

An automatic update waits, and tries again at its next run, while:

| Condition | Why |
|---|---|
| another `rot` command is running | only one change at a time |
| `/etc/nixos` has edits that are not built yet | it would build and stage them without asking; `rot apply` builds them |
| the machine runs on battery below 50 % | `rot.updates.minBattery`; on mains power it always runs |
| NetworkManager reports a metered connection | phone tethering and similar |
| `/nix` has less than 5 GiB free | `rot.updates.minFreeSpace`; `rot clean` frees space |

When a missed run is caught up at boot, it waits until the boot has
finished. After a failure, the next attempt waits a day, then two, four,
and then a week, so a broken release never makes the machine rebuild in a
loop. A manual `rot update` that succeeds clears the failure.

### Seeing what happened

```console
$ rot status          # the Updates section: ready, last check, waiting, failed
$ rot doctor          # warns about failures and waits that need you
$ journalctl -u rot-update    # the full log of the last runs
$ systemctl list-timers rot-update.timer    # when the next run is
```

### Settings

```console
$ rot set updates off                 # update only by hand
$ rot set updates on
$ rot set update-schedule weekly      # or daily (the default)
```

These write `updates.automatic` and `updates.schedule` in `rot.json`.
Everything else is a NixOS option, set in `rot.nix` or `configuration.nix`:

| Option | Default | Meaning |
|---|---|---|
| `rot.updates.automatic` | `true` | Run automatic updates (also `updates.automatic` in rot.json). |
| `rot.updates.schedule` | `"daily"` | `"daily"` or `"weekly"` (also `updates.schedule` in rot.json). |
| `rot.updates.minBattery` | `50` | On battery, run only at or above this charge; `100` waits for mains power, `0` ignores the battery. |
| `rot.updates.minFreeSpace` | `5` | GiB that `/nix` must have free. |
| `rot.updates.notify` | `true` | Notify logged-in users when an update is ready, and after three failures in a row. |

The timer is an ordinary systemd timer, so its schedule can be changed
further with `systemd.timers.rot-update.timerConfig` like any other.

## Updating by hand

```console
$ rot update --dry-run    # what the update brings; changes nothing
$ rot update              # update, build, use it from the next boot
$ rot update --now        # ... and switch to it right away
$ rot update --verbose    # with Nix's build output and every change listed
```

`rot update` shows, in order:

```
rot: Rot 0.1.0 → 0.2.0 (rev 1a2b3c4d5e6f → 9f8e7d6c5b4a)
rot: Nixpkgs 2026-12-03 → 2026-12-17
What's new:
  0.2.0 (2026-12-18): Faster boot and a calmer update notification.
    Fixed
      - …
rot: building pc from /etc/nixos
rot: package changes: 214 updated, 3 added, 1 removed, 40 rebuilt
  firefox: 133.0 → 134.0, +1.2 MiB
  …
rot: generation 42 is the default for the next boot; the running system is unchanged
```

The changelog comes from the `CHANGELOG.md` of the new release itself,
read from the source Nix just downloaded, and lists every version between
yours and the new one. Nothing else is downloaded for it.

If an automatic update already prepared the newest release, `rot update`
says so, and `rot update --now` switches to it without building again.

Details of what `rot update` changes and restores:

- Only the Rot input of `flake.lock` (the one named `host.input` in
  `/etc/rot/release.json`, normally `rot`) changes; Nixpkgs follows it.
  Other inputs stay.
- Before the change, `flake.lock` is copied to `/var/lib/rot/lock-backups/`
  (the newest 10 are kept). If the build fails or is interrupted, the
  previous `flake.lock` is put back and the system is unchanged.
- Updating the lockfile and writing the boot entry are separate steps. If
  staging fails after a successful build, `flake.lock` keeps the new
  revision and `rot apply` retries; Rot says which state it left.

## Going back

```console
$ rot rollback            # the generation before the next-boot default
$ rot rollback 41 --now   # a specific one, switched to at once
```

Or pick an older entry in the boot menu (hold Space while the machine
starts) for one boot. See [using-rot.md](using-rot.md#rolling-back).

## Which release you follow

`rot.url` in `/etc/nixos/flake.nix` names the Rot repository and, after a
slash, a branch or tag (`github:<owner>/rot/<branch>`). Updates follow that
branch. A tag never moves, so a host that names a tag stays on that release
until you change the line. To move to another release line, edit the line
(`rot edit flake`) and run `rot update`.

## Without Rot

Automatic updates are a plain systemd timer and service: `sudo systemctl
stop rot-update.timer` stops them until the next boot, and
`rot.updates.automatic = false` for good. By hand, the same update is:

```console
$ sudo nix flake update rot --flake /etc/nixos
$ sudo nixos-rebuild boot --flake /etc/nixos#<host>
```
