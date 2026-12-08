# Installing Rot on an Apple Silicon Mac

Rot runs on Apple Silicon Macs supported by Asahi Linux. Its machine
profiles cover the M1 models listed in [hardware.md](hardware.md); the first
target is the 13-inch MacBook Pro (M1, 2020). Hardware support comes from
Asahi Linux through nixos-apple-silicon; check the
[Asahi feature support pages](https://asahilinux.org/docs/platform/feature-support/overview/)
for what works on your model.

macOS stays installed and bootable. Rot lives next to it on the internal
SSD:

```
iBootSystemContainer | macOS (APFS) | Rot stub (APFS, 2.5 GB) | EFI - Rot (FAT32) | Rot (ext4 or LUKS2) | RecoveryOSContainer
                                      \-------- Asahi installer --------/   \-- rot-install --/
```

The Asahi installer creates the boot stub and the EFI system partition
(ESP) of this installation; `rot-install` creates the Linux partition in the
free space that remains. Nothing else on the disk is touched.

**Damaging the first or last partition or the partition table can make the
Mac unbootable until it is restored from another computer with
[idevicerestore](https://github.com/libimobiledevice/idevicerestore).**
Back up macOS before you start.

You need:

- macOS 13.5 or later, logged in as an administrator (the Asahi installer
  accepts 12.3 or later only in its expert mode);
- at least 30 GB of free space in macOS for Rot, on top of the space
  macOS keeps for itself (the Asahi installer leaves macOS at least 38 GB
  free);
- a USB stick of at least 4 GB that may be erased (a USB-C stick or an
  adapter);
- a network connection: Wi-Fi works in the installer once the firmware
  from step 1 is in place.

## 1. Prepare the Mac with the Asahi installer (in macOS)

Open Terminal in macOS and run:

```
curl https://alx.sh | sh
```

1. Enter your macOS administrator password. Do not enable expert mode.
2. If there is no free space yet, choose **`r` Resize an existing partition
   to make space for a new OS** and enter the new size of macOS (the space
   given up is for Rot; 1 GB here is 1,000,000,000 bytes). Resizing takes
   several minutes; do not use the Mac meanwhile.
3. Choose **`f` Install an OS into free space**, then
   **UEFI environment only**.
4. Give it the name `Rot` (this name appears in the boot picker). Accept
   the suggested size: the UEFI environment takes only the stub and the
   ESP, and the rest of the free space stays free for Rot.
5. Enter your password when asked, wait for the default boot volume to be
   set, read the final instructions and press Enter to shut down.

Owner authorization (in macOS recovery):

6. Wait 25 seconds after the Mac is off. Then press **and hold** the power
   button until "Loading startup options..." appears.
7. Choose **Rot** in the volume list. A "macOS Recovery" dialog appears
   briefly; if asked to select a volume to recover, choose your normal
   macOS volume and authenticate with your macOS credentials.
8. Follow the prompts of the Asahi step that opens: enter your macOS
   administrator password, agree to set a custom boot object and to put
   this boot volume into permissive security mode, and enter your
   administrator user name and password again. This is the machine owner's
   authorization Apple requires to boot anything other than macOS.
9. Restart when asked. The Mac starts into U-Boot (Asahi and U-Boot logos).
   Hold the power button to shut it down.

If you end up in a boot loop or are told macOS needs to be reinstalled, shut
down fully, boot macOS (hold the power button and choose it), run the Asahi
installer again and choose **`p` Repair an incomplete installation**.

The Asahi installer also copied the Mac's peripheral firmware (Wi-Fi,
Bluetooth, camera and similar, which Apple does not allow to be
redistributed) into `vendorfw/` on the new ESP. Rot loads it from there at
every boot; it is never copied into the Nix store or an image.

## 2. Write the installer to a USB stick

Download `rot-<version>-apple-silicon-aarch64-linux.iso` and `SHA256SUMS`
from the same release. In macOS:

```
shasum -a 256 rot-<version>-apple-silicon-aarch64-linux.iso
```

Compare the value with the line in `SHA256SUMS`. Then find the stick with
`diskutil list` (an `external, physical` disk; replace `N`, everything on it
is erased):

```
diskutil unmountDisk /dev/diskN
sudo dd if=rot-<version>-apple-silicon-aarch64-linux.iso of=/dev/rdiskN bs=4m
diskutil eject /dev/diskN
```

On Linux, use `dd ... of=/dev/sdX bs=4M conv=fsync oflag=direct
status=progress`. Write the image to the whole device; file-copying tools
such as unetbootin do not work.

## 3. Boot the installer from U-Boot

1. With the Mac off, plug in the stick (and a network cable or adapter if
   you do not use Wi-Fi). Press the power button normally.
2. U-Boot starts the stick by itself while the internal disk has no
   installed system. Otherwise, press a key when U-Boot offers to stop
   autoboot, then run:

   ```
   bootmenu -e
   ```

   press an arrow key quickly so it does not continue automatically, select
   `USB 0` and press Enter. If no `USB 0` entry is listed, press Escape, run
   `usb reset`, and try `bootmenu -e` again. As a last resort:
   `setenv boot_targets "usb" ; setenv bootmeths "efi" ; boot`.
3. The installer's boot menu starts the Rot installer after a few seconds.

If the volume label `rot-<version>-apple` is not found during boot, write the
image again with `dd` to the whole device, or try another port or stick.

## 4. Use rot-install

The installer starts on the first console; see
[install-pc.md](install-pc.md#4-use-rot-install) for the screens. On a
Retina display, choose a larger text size first. Wi-Fi uses iwd through
NetworkManager; choose a network in the installer or run `nmtui` on another
console (Alt+F2).

Storage differs from a PC:

- The installer identifies this installation's ESP from
  `/proc/device-tree/chosen/asahi,efi-system-partition`, which m1n1 sets
  for the OS you booted. It shows that partition and refuses to continue if
  it is missing.
- The Linux partition is created only in the free space that the Asahi
  installer left after the ESP. The review screen shows its exact range and
  every existing partition, which stays untouched. There is no whole-disk
  option for the internal SSD.
- The ESP is mounted at `/boot` and never formatted. Only boot files are
  written to it (`EFI/`, `loader/`, the kernels and initrds of generations,
  and the m1n1 payload `m1n1/boot.bin` with its recovery copies, see
  [recovery.md](recovery.md#apple-silicon-m1n1-payload)). `vendorfw/` and
  everything else on it are kept.
- Encryption (LUKS2) works as on PCs; the passphrase is asked for in the
  initrd with the internal keyboard.

The machine profile (for example MacBook Pro 13-inch M1) is detected from
the device tree and sets the laptop features and the Retina scale of the
built-in display.

## 5. First boot and dual boot

After installation the Mac starts Rot by default. To start macOS, shut down,
then press and hold the power button until the boot picker appears, select
macOS and choose Continue. To change the default, select the system, hold
Option and choose Always Use.

See [install-pc.md](install-pc.md#5-first-boot) for the `rot` commands.

## Keeping firmware and m1n1 current

- After a macOS update, refresh the peripheral firmware package: in macOS
  run `curl https://alx.sh | sh`, choose **Rebuild vendor firmware
  package**, select the Rot installation, then quit and restart. Rot loads
  the new files at the next boot; no rebuild is needed.
- The Asahi kernel, m1n1 payload and U-Boot are part of Rot and are updated
  with `rot update`.
- The first-stage m1n1 in the boot stub belongs to the Asahi installer. Its
  **Upgrade m1n1 on an existing OS** option is needed only when Rot's
  release notes say so.

Removing Rot means deleting its stub APFS container, its ESP and its Linux
partition, then growing the macOS container into the free space. Follow the
Asahi Linux partitioning documentation for the exact `diskutil` commands:
a mistake there can make the Mac unbootable.
