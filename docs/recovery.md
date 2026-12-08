# Recovery

From least to most invasive: pick an older generation in the boot menu,
roll back with `rot rollback`, repair from the installer media, and on
Apple Silicon, restore the m1n1 boot payload.

## Boot an older generation

Every successful `rot apply`, `rot update` or `nixos-rebuild` creates a
system generation, and the boot menu (systemd-boot) lists the most recent
ones: 10 on PCs, 6 on Apple Silicon, where the ESP is small
(`boot.loader.systemd-boot.configurationLimit`). Older generations stay on
disk until garbage collection and can still be selected with
`rot rollback`.

The menu is shown for 2 seconds by default (`boot.loader.timeout`). If it is
hidden, press or hold Space while systemd-boot starts. On Apple Silicon the
menu appears after U-Boot. Choose an older entry; the default entry is not
changed by this.

New entries are also checked automatically (systemd's boot assessment,
`boot.loader.systemd-boot.bootCounting`): a new generation gets three
attempts, and one that never gets as far as starting its services is
skipped in favour of the newest generation that did. A generation that
boots but misbehaves later (for example a desktop that does not start)
counts as booted; choose an older entry in the menu for that. On Apple
Silicon the automatic part depends on U-Boot being able to rename files on
the ESP; the menu works either way.

If an update reports that the ESP is full, nothing has changed: the
previous default entry and every listed generation still boot. Free space
by lowering `configurationLimit` (or deleting old generations with
`sudo nix-collect-garbage --delete-older-than 30d`) and run the update
again; the next boot loader installation removes the files of generations
that are no longer listed.

Editing kernel parameters from the menu is disabled, because it would give a
root shell without a password. Use the installer media instead.

## Roll back from a running system

```
rot generations          # list system generations, marking booted and current
rot rollback             # make the previous generation the default for the next boot
rot rollback --now       # also switch the running system to it
```

`rot rollback` changes which generation boots. It does not change
`/etc/nixos`: your edits stay, and `rot status` shows when the source differs
from the system that is booted. The exact host source and `flake.lock` each
generation was built from are kept with it, in
`/nix/var/nix/profiles/system-<N>-link/rot/host-source`, so you can compare or
copy them back. `rot update` keeps the last ten lock files in
`/var/lib/rot/lock-backups/`.

Without Rot's command the upstream tools do the same:

```
sudo nixos-rebuild boot --rollback      # or: switch --rollback
```

## Repair from the installer media

Boot the Rot installer (see [install-pc.md](install-pc.md) or
[install-apple-silicon.md](install-apple-silicon.md)) and choose
**Repair an existing installation** in `rot-install`. Recovery mode never
partitions or formats. It:

1. finds existing Rot installations and shows their disks, partitions and
   host configuration;
2. asks for the passphrase if the root file system is encrypted, and opens
   it with `cryptsetup`;
3. mounts the root file system at `/mnt` and the ESP at `/mnt/boot` (on
   Apple Silicon only the ESP that the firmware reports for this
   installation);
4. offers a shell inside the installed system (`nixos-enter`), editing
   `/mnt/etc/nixos`, or a new deployment of `/mnt/etc/nixos` with
   `nixos-install`. A deployment adds a generation and reinstalls the boot
   loader; it does not touch personal data, and an interrupted deployment
   can be retried.

The same steps by hand, on another console (Alt+F2):

```
lsblk -o NAME,SIZE,FSTYPE,LABEL,PARTLABEL,UUID
sudo cryptsetup open /dev/<root partition> root      # only if encrypted
sudo mount /dev/mapper/root /mnt                     # or /dev/<root partition>
sudo mount -o umask=077 /dev/<ESP> /mnt/boot
```

On Apple Silicon, the ESP of the installation you booted from is:

```
/dev/disk/by-partuuid/$(tr -d '\0' < /proc/device-tree/chosen/asahi,efi-system-partition)
```

Then either open a shell in the installed system:

```
sudo nixos-enter --root /mnt
# inside: make generation N the boot default
/nix/var/nix/profiles/system-N-link/bin/switch-to-configuration boot
```

or redeploy the configuration (the host name is the attribute under
`nixosConfigurations` in `/mnt/etc/nixos/flake.nix`):

```
sudo nixos-install --root /mnt --flake /mnt/etc/nixos#<host> --no-root-passwd
```

To reset a forgotten password, `sudo nixos-enter --root /mnt` and run
`passwd <user>`.

## Apple Silicon: m1n1 payload

The Mac's firmware starts the first-stage m1n1 in Rot's boot stub, which
loads `m1n1/boot.bin` from Rot's ESP. That file contains the second-stage
m1n1, the device trees and U-Boot. If it is broken, the Mac cannot reach
U-Boot, so neither the boot menu nor a USB stick helps. Rot keeps two
copies next to it:

| File | Written | Contains |
|---|---|---|
| `m1n1/boot.bin` | when a generation is made the boot default | the payload of that generation |
| `m1n1/boot.bin.previous` | just before `boot.bin` is replaced by a different payload | the payload that was installed before |
| `m1n1/boot.bin.known-good` | once per boot, after the system started completely | the payload this Mac last booted successfully |

`boot.bin.known-good` is never overwritten by an update or a retried update,
only after a boot that succeeded with a different payload.

**Restore from macOS** (also from macOS Recovery, Utilities > Terminal, if
macOS itself does not start):

1. Shut down, press and hold the power button, and start macOS.
2. `diskutil list` and find Rot's EFI partition: the `EFI` partition
   next to Rot's stub, labelled `EFI - ` and the name given in the Asahi
   installer (for example `EFI - Rot`).
3. Mount it and restore the payload:

   ```
   sudo diskutil mount diskXsY
   cp "/Volumes/EFI - Rot/m1n1/boot.bin.known-good" "/Volumes/EFI - Rot/m1n1/boot.bin"
   diskutil unmount diskXsY
   ```

   Use `boot.bin.previous` instead if that is the payload you want. Change
   nothing else on the partition.
4. Restart into Rot, choose a generation that works with that payload, and
   make it the default (`rot rollback`, or `sudo nixos-rebuild boot`) so
   `boot.bin` matches the booted system again.

**Restore from Linux** (a working Rot system or the installer, when U-Boot
still starts): the ESP is mounted at `/boot` on the installed system; copy
with `sudo cp /boot/m1n1/boot.bin.known-good /boot/m1n1/boot.bin`.

If the first-stage m1n1 or the boot stub itself is damaged, run the Asahi
installer from macOS and choose **Repair an incomplete installation** or
**Upgrade m1n1 on an existing OS**. If the Mac does not start at all, see
Apple's DFU restore procedure with
[idevicerestore](https://github.com/libimobiledevice/idevicerestore).

## What rollback does not restore

A generation contains the system software and its configuration. It does
not include:

- personal data and settings in home directories, and state under `/var`
  (databases, container images, service data). A service whose data format
  was upgraded may not read it with older software;
- the files in `/etc/nixos`, which stay as you left them (each generation's
  copy is in its `rot/host-source`);
- firmware: PC firmware updated through fwupd, and on Apple Silicon the
  system firmware from macOS updates and the peripheral firmware in
  `vendorfw/` on the ESP;
- files on the ESP outside the boot entries: the m1n1 payload stays the one
  installed last until another generation is made the default (selecting
  an older entry in the boot menu once does not change it), and anything
  else stored there is left alone;
- the partition layout, LUKS headers and passphrases, and user passwords
  (`users.mutableUsers`, the NixOS default, keeps passwords outside
  generations).

Keep backups of personal data; Rot does not make them.
