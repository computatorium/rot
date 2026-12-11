# Removing Rot

Rot is removed by the same command that installs it, run from the other
system: macOS on a Mac, and on a PC the other installed system or any
Linux live USB. Rot cannot remove itself while it runs; `rot uninstall`
only points here.

```
curl -fsSL https://<site>/install | sh -s -- --uninstall
```

1. **It looks, and changes nothing.** You see a plan: what it found, what
   it erases, which boot files and boot entries go, what is kept and where
   the freed space goes.
2. **You type `yes`.** Nothing changes before that; `q` quits. Where the
   system before Rot can take the freed space back, `g` gives it the
   space and `k` leaves it unused (the plan is shown again either way).
   The plan's default is what the Rot installer recorded.

To see the plan and stop: `curl -fsSL https://<site>/install | sh -s -- --uninstall --dry-run`.

Back up anything on Rot you want to keep first: its partitions are erased.

## What it recognizes

It removes only what the Rot installer made, recognized by exact names
and layout, never by size. Anything that looks like Rot but does not
match is left alone, and the command stops and lists it; remove it by
hand as below.

- **Mac:** a boot stub (a small APFS container) whose EFI partition right
  after it names that stub in `asahi/stub_info.json` and holds Rot's boot
  entries, followed by one Linux partition. Other Asahi systems, such as
  Fedora Asahi Remix, have their own stub and are not touched.
- **PC beside another system:** a 1 GiB partition named `rot-boot`
  (label `ROTBOOT`) directly followed by a partition named `rot`, ext4 or
  encrypted, whose boot entries are all Rot's.

## What happens on a Mac

Rot's stub, EFI partition and Linux partition are deleted with
`diskutil`. If they sit directly after macOS, macOS grows into the space
(`diskutil apfs resizeContainer`) unless you type `k`; this can make
Terminal seem frozen for a few minutes. If another system sits between
macOS and Rot, the space stays free. Afterwards choose macOS in
System Settings > General > Startup Disk if the Mac started Rot by
default.

## What happens on a PC

- **Boot files** on the shared EFI system partition: Rot's entries that
  start the other systems (`loader/entries/rot-chainload-*.conf`) are
  removed. If no other system uses systemd-boot, systemd-boot and its
  settings go too, and `EFI/BOOT/BOOTX64.EFI` is given back to Windows
  Boot Manager (or to the other system's shim) when it held systemd-boot.
  If another system also uses systemd-boot, it stays, and only the lines
  in `loader/loader.conf` that choose Rot go. Windows' and other systems'
  files are never touched.
- **Boot list:** the firmware entry that starts Rot is deleted and the
  other system moves to the front.
- **Partitions:** Rot's two partitions are erased and deleted.
- **Space:** the Rot installer records on Rot's boot partition
  (`rot/alongside.json`) whether it made room by shrinking a partition.
  If it did, and that partition still comes right before Rot, is NTFS or
  ext4, not in use and clean, the plan gives it back its size from before
  (`ntfsresize` or `resize2fs`) unless you type `k`. If Rot went into free
  space, the space stays free. Without a record (an installation that
  did not finish), the partition right before Rot is offered under the
  same conditions: type `g` if Rot was installed by shrinking it.
  Otherwise the plan says why the space stays; Windows' Disk Management
  (Extend Volume) or the other system's partition tool can use it later.

If Rot is the only system on the PC, nothing would start afterwards, so
the command stops: install another system instead, which can use Rot's
partitions or the whole disk. If Rot has a disk of its own next to
another system's disk, the command leaves that disk alone too; erase it
with the other system's disk tool (Windows: Disk Management).

## By hand: Mac

**A mistake here can make the Mac unbootable until it is restored from
another Mac.** First make macOS the default (System Settings > General >
Startup Disk). Then, in Terminal, find Rot's partitions with
`diskutil list`: the small APFS container named after Rot (usually
2.5 GB), then its EFI partition and its Linux partition. Never delete the first
(`Apple_APFS_ISC`) or the last (`Apple_APFS_Recovery`) partition. With your
own identifiers:

```
diskutil apfs deleteContainer disk0sN      # Rot's boot stub container
diskutil eraseVolume free free disk0sN     # Rot's EFI partition
diskutil eraseVolume free free disk0sN     # Rot's Linux partition
diskutil apfs resizeContainer disk0s2 0    # give the space back to macOS
```

The [Asahi Linux partitioning cheatsheet](https://asahilinux.org/docs/sw/partitioning-cheatsheet/)
explains each command and what to do if the resize fails (repair the
macOS container from recoveryOS, then resize again).

## By hand: PC

Start the other system, then:

1. Delete Rot's two partitions, its 1 GiB boot partition and its root
   partition. On Windows use Disk Management, then extend the Windows
   partition into the free space.
2. Remove the boot entry. Linux: `sudo efibootmgr` lists the entries and
   `sudo efibootmgr -b <number> -B` deletes one. Windows, as administrator:
   `bcdedit /enum firmware`, then `bcdedit /delete {<id>}`.
3. On the EFI system partition, delete `loader/entries/rot-chainload-*.conf`.
   Delete `EFI/systemd` and `loader` too, unless another installed system
   also uses systemd-boot. If `EFI/BOOT/BOOTX64.EFI` is a copy of
   `EFI/systemd/systemd-bootx64.efi`, replace it with Windows'
   `EFI/Microsoft/Boot/bootmgfw.efi` (or delete it on a Linux-only PC).
