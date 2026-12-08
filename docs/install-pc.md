# Installing Rot on an x86-64 PC

Rot installs on 64-bit x86 PCs that boot through UEFI. Legacy BIOS (CSM)
installations are not supported.

You need:

- a USB stick of at least 4 GB that may be erased (an offline image needs
  more; see its size on the release page),
- a disk or free space of at least 20 GB for Rot (more for full desktops),
- a network connection, unless you use an offline image and its reference
  selection (see [Offline installation](#offline-installation)),
- a backup of anything you care about on the target disk.

## 1. Download and check the image

Download `rot-<version>-pc-x86_64-linux.iso` and `SHA256SUMS` from the same
release, then check the image:

```
sha256sum -c --ignore-missing SHA256SUMS
```

The line for the image must end in `OK`. On macOS use
`shasum -a 256 rot-<version>-pc-x86_64-linux.iso` and compare the value with
the line in `SHA256SUMS`.

## 2. Write the image to the USB stick

The image is a hybrid ISO and must be written to the whole device, not to a
partition, and not unpacked onto a file system. Tools that copy files onto
a stick (unetbootin and similar) are not supported.

On Linux, find the stick with `lsblk -o NAME,SIZE,MODEL,TRAN`, then
(replace `sdX`; everything on it is erased):

```
sudo dd if=rot-<version>-pc-x86_64-linux.iso of=/dev/sdX bs=4M conv=fsync oflag=direct status=progress
```

On macOS, find the stick with `diskutil list` (an `external, physical`
disk), then:

```
diskutil unmountDisk /dev/diskN
sudo dd if=rot-<version>-pc-x86_64-linux.iso of=/dev/rdiskN bs=4m
```

On Windows, use a raw image writer in "DD" mode.

## 3. Boot the installer

1. In the firmware setup, make sure the machine boots in UEFI mode and
   turn **Secure Boot off**: Rot's kernels and boot loader are not signed
   for Secure Boot.
2. Plug in the stick and open the firmware boot menu (often F12, F11, F10,
   F8 or Esc right after power-on). Choose the entry for the stick that is
   marked `UEFI`.
3. The boot menu shows the Rot installer entry; it starts after a few
   seconds.

If the machine was started in legacy mode anyway, the live system still
starts, but `rot-install` stops before any change and tells you to restart
in UEFI mode.

The installer starts by itself on the first console. Other consoles
(Alt+F2 to Alt+F6) have a shell as the user `nixos`, who can use `sudo`
without a password. If you leave the installer, run `rot-install` to start
it again. Rot's documentation is in `/run/current-system/sw/share/doc/rot`;
`nixos-help` opens the NixOS manual.

## 4. Use rot-install

`rot-install` is a keyboard-driven text interface. The bottom line lists the
keys of the current screen; help and a shell escape are always available and
return to the same place. Going back never loses what you entered. On a
high-resolution screen, choose a larger text size first (it uses the Terminus
console fonts; in a terminal emulator, use that terminal's own font size).

The installer probes the hardware once at the start; refresh it explicitly
after plugging in devices. Nothing is written before the final confirmation.

**Network.** Wired networks connect automatically. For Wi-Fi, choose a
network in the installer, or run `nmtui` on another console. The installer
checks whether the release and the binary caches are reachable.

**Hardware.** The installer shows what it detected (machine, CPU, graphics,
storage, network, input, battery, Bluetooth, displays), the matching machine
profile, and its recommendations with reasons. Every recommendation can be
overridden. Special NVIDIA drivers are offered only for precisely identified
GPUs; see [hardware.md](hardware.md).

**Storage.** Choose one of:

- *Whole disk*: a new GPT with an EFI system partition and a Linux root
  partition. Everything on the disk is erased.
- *Free space*: the EFI system partition already on the disk is reused, and
  the root partition is created in a free range you pick. Other partitions
  are kept.
- *Prepared partitions*: you choose an existing EFI system partition and an
  existing partition for the root file system, which is then formatted.

The root file system is ext4. Optionally it is encrypted with LUKS2; the
passphrase is asked for at boot. There is no recovery without the
passphrase.

Before anything is written, the review screen shows each disk by model,
serial number, size and path, every partition with its exact start, end and
size, and every operation (create, format, encrypt). Names are never
shortened. The disk identity is checked again right before writing; if
anything changed, the installer stops.

**Account, locale, keyboard, time zone.** One administrator account (in the
`wheel` and `networkmanager` groups) with a password. Passwords are passed
to the installed system only through standard input; they are not written
to any file or log.

**Desktop, software and appearance.** Sway is preselected; other desktops,
or a console-only system, can be chosen. Software groups show why each is
selected (required by the session, recommended, already part of this
desktop, or detected hardware). Required components cannot be removed;
recommended ones can. Changing the desktop recalculates untouched defaults
and keeps your explicit choices where they still apply.

**Boot and login.** Boot menu timeout, splash screen, and optional
automatic login.

The summary lists all choices and lets you edit any of them. After you
confirm, the installer:

1. builds or fetches the complete system and checks that everything needed
   is available, before any disk change;
2. partitions, encrypts and formats as reviewed;
3. writes the host configuration to `/etc/nixos` on the new system and
   installs it with `nixos-install`;
4. sets the passwords.

If deployment fails after formatting (for example the network dropped),
retry from the installer; it does not format again. See
[recovery.md](recovery.md) for repairing an installation later.

## Offline installation

The standard image needs the network: it fetches the system from the binary
caches. An image built with the offline closure
(`rot-<version>-pc-offline-x86_64-linux.iso`, when a release provides it)
contains the reference system: the Sway desktop with its default software
groups. Installing that selection works without a network; the parts
specific to your machine (configuration files, initrd, boot entries) are
built locally. If your selection needs anything not on the image, the
installer says so before changing any disk and asks for a network
connection.

## 5. First boot

Remove the stick and restart. With encryption, enter the passphrase at the
prompt. Log in with your account.

- `rot status` shows the release, the host and the booted system.
- `rot edit` opens the configuration in `/etc/nixos`; `rot apply` builds it
  and prepares it for the next boot (`rot apply --now` switches
  immediately).
- `rot update` updates Rot and prepares the new system for the next boot.
- `rot theme light|dark|toggle` changes your session's appearance.
- `nix shell nixpkgs#<package>` runs software temporarily; add packages
  permanently with `environment.systemPackages` in
  `/etc/nixos/configuration.nix`.

The configuration is ordinary NixOS: `nixos-rebuild` and the NixOS manual
work as usual.
