# Installing Rot on a PC

Rot runs on 64-bit x86 PCs that start through UEFI. Back up anything you
care about first.

## One command

On the PC, in a terminal of any Linux system (an installed one or a live
USB), run the command from Rot's website (`<site>` is its address):

```
curl -fsSL https://<site>/install | sh
```

1. **It looks, and changes nothing.** You see a short plan: the computer,
   its disks and what is on them, where Rot will go and what will be
   downloaded. Each value is marked `detected` or `default`.
2. **You press Enter.** It downloads the Rot installer image, checks it
   against the SHA-256 built into the command, and starts the Rot
   installer from it. Nothing is installed on the system you ran it from.
3. **The Rot installer asks the rest**: your name and password, language,
   keyboard, desktop and look. Each choice has a one-line explanation and
   a sensible default. It then shows every disk change it will make and
   asks once more before making them.

To see the plan and stop: `curl -fsSL https://<site>/install | sh -s -- --dry-run`.

## Where Rot goes

The command picks the first of these that works:

1. **Free space**: an unused area of at least 22.5 GB on an internal disk
   that has an EFI system partition. Nothing there now is moved or resized.
2. **Space from another system**: an NTFS (Windows) or ext4 partition that
   is not in use and can give 22.5 GB while keeping what it holds plus
   21.5 GB. Windows must be shut down fully: hold Shift while choosing Shut
   down, or turn off Fast Startup.
3. **A USB stick**, when there is no room. The plan lists the USB sticks
   that are plugged in; type the name of one (for example `sdb`) and it is
   erased, written, read back and compared with the image, and ejected.
   Then start the PC from it, as described at the end. Ask for this route
   directly with `sh -s -- --usb`.

Rot never resizes BitLocker, LUKS, LVM, btrfs, XFS or ZFS, or anything that
is mounted. The plan says why a partition was left alone.

## Dual boot

Rot adds a 1 GiB boot partition and its root partition, adds its boot
files to the existing EFI system partition without changing the files of
other systems, and adds a "Rot" entry to the firmware's boot list. Rot's
boot menu lists Rot and the systems already there; the firmware's own boot
menu (often F12, F11, F10 or Esc right after power-on) reaches every
system too.

Rot's boot loader is not signed for Secure Boot: turn Secure Boot off in
the firmware settings before starting Rot. If Windows uses BitLocker,
changing Secure Boot makes it ask for the recovery key once; have it ready
from your Microsoft account.

## If something fails

- Every stop says whether anything was changed. Nothing on the disks is
  changed before the Rot installer's own confirmation.
- Downloads resume: run the command again. They are kept in
  `~/.cache/rot-install-<version>` (or in `ROT_DOWNLOAD_DIR`) until Rot is
  installed.
- A download that does not match its SHA-256 is deleted. Run the command
  again; if it repeats, use another network.
- "could not be started from the image on this system": the running kernel
  lacks loop, ISO 9660, squashfs or overlayfs support. Use `--usb`.
- If the Rot installer stops after changing the disks, its log is
  `~/.cache/rot-install-<version>/install.log` (read it with `sudo`). Run
  the command again; it does not format again. See
  [recovery.md](recovery.md) for repairs later.

## Removing Rot

Start the other system, then:

1. Delete Rot's two partitions, its 1 GiB boot partition and its root
   partition (the Rot installer's summary named them). On Windows use Disk
   Management, then extend the Windows partition into the free space.
2. Remove the boot entry. Linux: `sudo efibootmgr` lists the entries and
   `sudo efibootmgr -b <number> -B` deletes one. Windows, as administrator:
   `bcdedit /enum firmware`, then `bcdedit /delete {<id>}`.
3. On the EFI system partition, delete `EFI/systemd` and `loader`, unless
   another installed system also uses systemd-boot.

## After installing

- `rot status` shows the release, the host and the booted system.
- `rot edit` opens the configuration in `/etc/nixos`; `rot apply` builds it
  for the next boot (`rot apply --now` switches immediately).
- `rot update` updates Rot.
- `rot theme light|dark|toggle` changes the look of your session.

The configuration is ordinary NixOS: `nixos-rebuild` and the NixOS manual
work as usual.

## Making a USB stick by hand

Download `rot-<version>-pc-x86_64-linux.iso` from the website and compare
its SHA-256 with the value printed next to it there:

```
sha256sum rot-<version>-pc-x86_64-linux.iso           # Linux
shasum -a 256 rot-<version>-pc-x86_64-linux.iso       # macOS
Get-FileHash rot-<version>-pc-x86_64-linux.iso        # Windows PowerShell
```

Write it to the whole stick (everything on it is erased), not to a
partition and not by copying files:

- Linux: find the stick with `lsblk -o NAME,SIZE,MODEL,TRAN`, then
  `sudo dd if=rot-<version>-pc-x86_64-linux.iso of=/dev/sdX bs=4M conv=fsync oflag=direct status=progress`.
- macOS: find it with `diskutil list` (an `external, physical` disk), then
  `diskutil unmountDisk /dev/diskN` and
  `sudo dd if=rot-<version>-pc-x86_64-linux.iso of=/dev/rdiskN bs=4m`.
- Windows: a raw image writer in DD mode (for example Rufus in "DD image"
  mode).

Start the PC from the stick: open the firmware's boot menu and choose the
stick's UEFI entry, with Secure Boot off. The Rot installer starts by
itself on the first console (the other consoles, Alt+F2 to Alt+F6, have a
shell as `nixos` with passwordless `sudo`; `rot-install` starts it again).
From the stick it can also use a whole disk (erasing it) or existing
partitions, and encrypt the root file system with LUKS2.
