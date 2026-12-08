# Installing Rot on a Mac with Apple silicon

Rot installs beside macOS on Macs with Apple silicon that Asahi Linux
supports; [hardware.md](hardware.md) lists the models Rot has machine
profiles for, and the
[Asahi feature support pages](https://asahilinux.org/docs/platform/feature-support/overview/)
say what works on each. macOS stays installed and starts as before. Back up
macOS first.

You need macOS 13.5 or later, an administrator account, and room for Rot
(30 GB at least) while macOS keeps 40 GB free.

## One command

In macOS, open Terminal and run the command from Rot's website (`<site>` is
its address):

```
curl -fsSL https://<site>/install | sh
```

1. **It looks, and changes nothing.** You see a short plan: the Mac, macOS,
   other systems already on the disk (left untouched), and how much room
   Rot gets. By default Rot uses free space if there is enough; otherwise
   macOS keeps what it uses plus 60 GB (at least half the disk) and Rot
   gets the rest. Type another size for macOS, such as `300GB`, to change
   it.
2. **You press Enter.** It downloads Rot and the Asahi Linux installer (the
   tool that sets up booting for Linux on Apple silicon) and checks both
   against the SHA-256 values built into the command.
3. **The Asahi Linux installer resizes macOS and sets up booting.** It
   offers only Rot. The plan shows the answers to its questions; usually:
   `r` and the size from the plan to make room, then `f`, `1`, and Enter
   twice. It then asks for your macOS password.
4. **One restart to authorize Rot.** As the installer explains: shut down,
   wait 25 seconds, press and hold the power button until "Loading startup
   options" appears, choose Rot, and follow the prompts (your macOS
   password; allow the custom boot object). This is how Apple requires the
   Mac's owner to approve another system.
5. **Rot's first start** asks for your name and password, language,
   keyboard, desktop and look, then starts the desktop.

To see the plan and stop: `curl -fsSL https://<site>/install | sh -s -- --dry-run`.

## Dual boot

```
iBoot system | macOS | Rot boot stub (2.5 GB) | Rot EFI | Rot root | macOS recovery
```

The Mac starts Rot by default after installation. To start macOS, shut
down, press and hold the power button until the startup options appear,
choose macOS and Continue. To change the default, hold Option while
choosing and pick "Always Use", or use System Settings > General > Startup
Disk in macOS.

The Asahi Linux installer copies the Mac's peripheral firmware (Wi-Fi,
Bluetooth, camera and others, which Apple does not allow to be
redistributed) to Rot's EFI partition, and Rot loads it from there.

## Keeping firmware and m1n1 current

- After a macOS update, refresh Rot's copy of the firmware: in macOS run
  `curl -fsSL https://<site>/install | sh -s -- --maintain` and choose `v`.
  Rot loads the new files at its next start.
- The Asahi kernel, m1n1 and U-Boot are part of Rot and update with
  `rot update`. The first-stage m1n1 in the boot stub is updated with the
  same `--maintain` command, option `m`, only when Rot's release notes say
  so.

## If something fails

- Every stop before the Asahi Linux installer starts says that nothing was
  changed. Downloads resume when you run the command again.
- If the installation was interrupted, or the Mac loops at startup or says
  macOS must be reinstalled: shut down fully, start macOS (hold the power
  button and choose it), run the command with `--maintain` and choose `p`
  to finish the installation.
- If there is not enough room, the plan says how much to free in macOS.
  Old Time Machine snapshots and a pending macOS update can block resizing
  even when space looks free.
- The Asahi Linux installer's log is `installer.log` in the download
  folder, which the message names.
- [recovery.md](recovery.md) covers repairing an installed Rot.

## Removing Rot

**A mistake here can make the Mac unbootable until it is restored from
another Mac.** First make macOS the default (System Settings > General >
Startup Disk). Then, in Terminal, find Rot's partitions with
`diskutil list`: the 2.5 GB APFS container named Rot, then its EFI
partition and its Linux partition. Never delete the first (`Apple_APFS_ISC`)
or the last (`Apple_APFS_Recovery`) partition. With your own identifiers:

```
diskutil apfs deleteContainer disk0sN      # Rot's 2.5 GB stub container
diskutil eraseVolume free free disk0sN     # Rot's EFI partition
diskutil eraseVolume free free disk0sN     # Rot's Linux partition
diskutil apfs resizeContainer disk0s2 0    # give the space back to macOS
```

The resize can make Terminal seem frozen for a few minutes. The
[Asahi Linux partitioning cheatsheet](https://asahilinux.org/docs/sw/partitioning-cheatsheet/)
explains each command and what to do if the resize fails.

## After installing

See [install-pc.md](install-pc.md#after-installing) for the `rot` commands.
