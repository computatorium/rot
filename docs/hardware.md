# Hardware

Rot keeps NixOS's broad driver and firmware coverage and adds a few explicit
choices on top. Detection suggests those choices; it never proves that a
device works, and every suggestion can be changed.

## Detection in the installer

`rot-install` probes once when it starts and again only when you ask it to
refresh. It reads Linux's own data:

| What | Source |
|---|---|
| Architecture, boot mode | `uname`, presence of `/sys/firmware/efi` |
| Machine and model | device-tree `compatible` (Apple Silicon), DMI (`/sys/class/dmi/id`) on PCs |
| CPU, GPU, other PCI and USB devices | `/proc/cpuinfo`, PCI and USB vendor and device IDs (`lspci`, `lsusb`) |
| Storage | `lsblk` and udev properties (model, serial, size, transport, partitions) |
| Network, Bluetooth, input | `/sys/class/net`, `/sys/class/bluetooth`, udev input devices |
| Battery, lid | `/sys/class/power_supply`, lid switch input device |
| Displays | DRM connectors and EDID in `/sys/class/drm` |
| Kernel modules for this machine | `nixos-generate-config --show-hardware-config` |

Each recommendation shows its reason, for example "battery found: laptop
power management". What you accept is written to `/etc/nixos/rot.nix` as
ordinary options (`rot.hardware.*`, `hardware.bluetooth.enable`, ...) and
can be changed there later. Hardware that is not recognised gets the
generic configuration for its platform, and the installer says so.

## Known machine profiles

A profile (`rot.hardware.machine`) sets defaults that the hardware
determines: laptop features, the built-in display and its scale, special
devices. All are `mkDefault` and can be overridden.

| Profile | Machine | Laptop | Built-in display | Notes |
|---|---|---|---|---|
| `apple-j293` | MacBook Pro (13-inch, M1, 2020) | yes | `eDP-1`, scale 2 | Touch Bar through tiny-dfr; speakers through the Asahi DSP chain with speakersafetyd |
| `apple-j313` | MacBook Air (M1, 2020) | yes | `eDP-1`, scale 2 | speakers through the Asahi DSP chain with speakersafetyd |
| `apple-j274` | Mac mini (M1, 2020) | no | none | HDMI depends on the monitor; some need m1n1 display options (`boot.m1n1ExtraOptions`) |
| `apple-j314s` | MacBook Pro (14-inch, M1 Pro, 2021) | yes | `eDP-1`, scale 2 | the notch area is hidden by default |
| `apple-j316s` | MacBook Pro (16-inch, M1 Pro, 2021) | yes | `eDP-1`, scale 2 | the notch area is hidden by default |
| `generic-pc` | any x86-64 UEFI PC | from detection | none | standard firmware and drivers |

Apple machines are matched by their device-tree `compatible` string. The
list lives in `catalog.nix`; adding a machine there is enough for the
installer to recognise it.

`rot.hardware.laptop` enables power-profiles-daemon (balanced by default,
switchable with `powerprofilesctl` or the desktop's control), UPower for
battery state, and logind's lid handling: suspend when the lid closes, also
on external power, nothing while docked with an external display. No CPU
frequency governor is forced. Suspend uses whatever the firmware offers
(`cat /sys/power/mem_sleep`): S3 or s2idle on PCs, s2idle on Apple Silicon.

## Firmware, microcode and Bluetooth

- PCs: Linux's redistributable firmware is installed in full, so devices
  added later work. Early CPU microcode for the detected vendor comes from
  `hardware-configuration.nix`. Device and UEFI firmware updates come
  through fwupd from LVFS: `fwupdmgr refresh`, `fwupdmgr get-updates`,
  `fwupdmgr update` (or the desktop's software/firmware tool). UEFI updates
  are applied by the firmware during the next restart.
- Apple Silicon: system firmware is updated by macOS updates; the
  peripheral firmware on the ESP is refreshed with the Asahi installer (see
  below). There is no firmware updater on the Linux side.
- Bluetooth is on for every Apple Silicon Mac, and on PCs when the
  installer found a controller (`hardware.bluetooth.enable` in `rot.nix`).
  The Bluetooth service starts only when a controller is present.

## Graphics drivers

Intel, AMD and Apple GPUs use Mesa from Nixpkgs; there is nothing to choose.

NVIDIA GPUs use **nouveau** by default (`rot.hardware.nvidia = "none"`).
NVIDIA's own driver is offered only when the installer identifies the GPU
precisely by its PCI device ID, never by the vendor name alone:

| GPU generation | Offered | Option |
|---|---|---|
| Turing (GTX 16xx, RTX 20xx) and newer | NVIDIA open kernel modules, current stable driver | `rot.hardware.nvidia = "open"` |
| Maxwell, Pascal, Volta | closed kernel module, 580 driver branch | `rot.hardware.nvidia = "proprietary"` |
| Kepler and older, or not identified | nothing; nouveau stays | `"none"` |

With either choice, video memory is preserved across suspend
(`hardware.nvidia.powerManagement.enable`), which Wayland sessions need to
resume correctly.

The NVIDIA driver is unfree; choosing it allows exactly its packages and
nothing else. Another driver branch can be selected with
`hardware.nvidia.branch` or `hardware.nvidia.package`. Laptops with two GPUs
(PRIME) need `hardware.nvidia.prime.*` in `configuration.nix`; Rot does not
guess the bus IDs.

Rot does not force variable refresh rate, tearing, a render deadline or a
performance governor on any GPU.

## Displays and scaling

There is no global scale. Scaling is per output and belongs to the
compositor or desktop:

- `rot.hardware.internalDisplay = { name = "eDP-1"; scale = 2.0; }` applies
  to the built-in panel only, in the window-manager profiles (for example a
  Sway `output eDP-1 scale 2` rule). The Retina machine profiles set it;
  on other machines it stays unset unless you set it.
- External displays start at the compositor's default. Set them in the
  compositor's own configuration, for example in `~/.config/sway/config`:

  ```
  output "Dell Inc. DELL U2720Q ABCD123" scale 1.5
  ```

  Using the make, model and serial (`swaymsg -t get_outputs`) keeps the
  setting with the monitor whichever port it uses.
- Full desktops (Plasma, GNOME, Xfce, ...) keep their own per-user display
  settings, which override Rot's default for the built-in panel.

EDID sizes are treated as hints: some monitors report none or wrong ones.

## Hotplug, docking and lids

Rot runs no hardware daemon. The kernel and udev handle device hotplug,
and the selected desktop handles output changes: Sway enables new outputs
and applies matching `output` rules; full desktops use their display
settings. Lid and docking behaviour is logind's (above); a desktop's own
power settings may take over while it runs. Hardware that was absent during
installation still works later, because drivers and firmware are not
trimmed to what was detected.

## Apple Silicon

Hardware support is Asahi Linux's, through nixos-apple-silicon. Check the
[Asahi feature support pages](https://asahilinux.org/docs/platform/feature-support/overview/)
for your model before relying on a feature; anything listed there for the
Asahi kernel works in Rot too.

- Peripheral firmware (Wi-Fi, Bluetooth, camera, ...) is loaded from the
  ESP at each boot; refresh it after macOS updates with the Asahi installer
  ([install-apple-silicon.md](install-apple-silicon.md#keeping-firmware-and-m1n1-current)).
- Speakers are driven through the Asahi DSP chain and protected by
  speakersafetyd; both are platform requirements and cannot be removed.
- The Touch Bar (13-inch MacBook Pro) shows function and media keys through
  tiny-dfr.
- Firmware and boot pickers before m1n1 are Apple's; Rot's branding starts
  with the Linux boot.

### 16K pages

The Asahi kernel uses 16 KiB memory pages; most Linux software on ARM64
assumes nothing about page size, but some assumes 4 KiB and fails to start
or crashes. This affects mainly emulators and JIT-based tools, some
prebuilt binaries, and anything that runs x86-64 code. Packages from
Nixpkgs built for aarch64-linux generally work. For x86-64 programs, the
optional `x86-translation` group provides FEX inside a muvm micro-VM, which
has its own 4 KiB-page kernel; it is slower than native code and not every
program works. Flatpak and AppImage run ARM64 applications only.
