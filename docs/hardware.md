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
| Hypervisor | `systemd-detect-virt --vm`, else the DMI vendor and product (QEMU, KVM, VirtualBox, VMware, Hyper-V, Apple Virtualization, Parallels, Xen) |
| Machine and model | device-tree `compatible` (Apple Silicon), DMI (`/sys/class/dmi/id`) on PCs |
| CPU, GPU, other PCI and USB devices | `/proc/cpuinfo`, PCI and USB vendor and device IDs (`lspci`, `lsusb`) |
| Storage | `lsblk` and udev properties (model, serial, size, transport, partitions) |
| Network, Bluetooth, input | `/sys/class/net`, `/sys/class/bluetooth`, udev input devices |
| Battery, lid | `/sys/class/power_supply`, lid switch input device |
| Displays | DRM connectors and EDID in `/sys/class/drm` |
| Fingerprint reader | USB IDs against the readers libfprint supports (`/etc/rot/fingerprint-readers`, generated from Nixpkgs' libfprint) |
| Kernel modules for this machine | `nixos-generate-config --show-hardware-config` |

Each recommendation shows its reason, for example "battery found: laptop
power management". What you accept is written to `/etc/nixos/rot.nix` as
ordinary options (`rot.hardware.*`, `hardware.bluetooth.enable`, ...) and
can be changed there later. Hardware that is not recognised gets the
generic configuration for its platform, and the installer says so.

The platform follows from the architecture and the hypervisor: `vm` in any
virtual machine ([vm.md](vm.md)), `apple-silicon` on an ARM64 machine whose
device tree names an Apple SoC, `pc` on x86-64 hardware. Other ARM64
machines are refused, as are PCs and VMs started in legacy BIOS mode.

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

Virtual machines use no profile.

Apple machines are matched by their device-tree `compatible` string. The
list lives in `catalog.nix`; adding a machine there is enough for the
installer to recognise it.

`rot.hardware.laptop` (suggested when a battery, a lid switch or a portable
DMI chassis type is found) enables power-profiles-daemon (balanced by
default, switchable with `powerprofilesctl` or the desktop's control),
UPower for battery state, iio-sensor-proxy for the light and orientation
sensors of convertibles (started by udev only where a sensor exists), and
logind's lid handling: suspend when the lid closes, also on external power,
nothing while docked with an external display. power-profiles-daemon is the
only power manager; to use TLP or auto-cpufreq instead, set
`services.power-profiles-daemon.enable = false;` (NixOS refuses to combine
them). No CPU frequency governor is forced.

Suspend uses whatever the firmware offers (`cat /sys/power/mem_sleep`): S3
or s2idle on PCs, s2idle on Apple Silicon. Hibernation needs a swap
partition or file at least as large as the memory in use and
`boot.resumeDevice`; Rot sets up neither by default.

## Input

Touchpads tap to click and ignore touches while you type in every desktop:
Sway and niri set both in their configuration, GNOME, Plasma, Cinnamon and
Hyprland do so by default, X11 sessions get them from libinput
(`services.libinput.touchpad.*`), and MATE from its settings database.
Each desktop's own settings change them per user.

## Firmware, microcode and Bluetooth

- PCs: Linux's redistributable firmware (`hardware.enableRedistributableFirmware`)
  is installed in full, so Wi-Fi (Intel, Realtek, MediaTek, Qualcomm,
  Broadcom brcmfmac), Bluetooth and GPU firmware is there for devices added
  later too. Early CPU microcode for the detected vendor only comes from
  `hardware-configuration.nix`. Device and UEFI firmware updates come
  through fwupd from LVFS: `fwupdmgr refresh`, `fwupdmgr get-updates`,
  `fwupdmgr update` (or the desktop's software/firmware tool). UEFI updates
  are applied by the firmware during the next restart. Broadcom Wi-Fi chips
  that need the closed `wl` driver (BCM4360 and relatives) are not set up;
  the installer warns about network controllers that no driver claimed.
- Thunderbolt and USB4 docks and eGPUs are authorized with bolt (`boltctl`,
  or the desktop's settings) where the firmware asks the OS to authorize
  devices; bolt starts only when a Thunderbolt controller exists.
- Apple Silicon: system firmware is updated by macOS updates; the
  peripheral firmware on the ESP is refreshed with the Asahi installer (see
  below). There is no firmware updater on the Linux side.
- Bluetooth is on for every Apple Silicon Mac, and on PCs when the
  installer found a controller (`hardware.bluetooth.enable` in `rot.nix`).
  The Bluetooth service starts only when a controller is present.
- Virtual machines get no firmware or microcode; the host provides both.

## Graphics drivers

Intel, AMD and Apple GPUs use Mesa from Nixpkgs; there is nothing to choose.
Systems with two Intel or AMD GPUs use the one that drives the display and
run programs on the other with `DRI_PRIME=1`.

AMD's first two GCN generations (Southern Islands: HD 7000, R7/R9 2xx; Sea
Islands: Kaveri, Kabini, Bonaire, Hawaii) are driven by the older `radeon`
kernel driver by default. The installer names such GPUs and the switch to
`amdgpu` (Vulkan, usually faster, but no analog outputs):
`hardware.amdgpu.legacySupport.enable = true;`.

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
`hardware.nvidia.branch` or `hardware.nvidia.package`.

**Hybrid laptops (PRIME).** When a laptop has one NVIDIA GPU next to an
Intel or AMD GPU that the firmware booted with (the one driving the panel),
the installer suggests the open modules for Turing and newer and writes
the two PCI bus IDs to `rot.nix` (`hardware.nvidia.prime.intelBusId` or
`amdgpuBusId`, and `nvidiaBusId`). Rot then turns on render offload: the
integrated GPU drives the displays, `nvidia-offload <program>` runs a
program on the NVIDIA GPU, and with the open modules the NVIDIA GPU powers
down when idle. Older NVIDIA GPUs in hybrid laptops keep nouveau unless you
choose the driver. Desktops with several GPUs get no PRIME setup; set
`hardware.nvidia.prime.sync.enable` or `reverseSync.enable` yourself if you
need them.

**Safe graphics.** On PCs the boot menu has a second entry for the default
generation, "(safe graphics)", which boots with `nomodeset`: no GPU driver,
only the firmware framebuffer. Use it when a driver update leaves the
screen black, then fix or roll back. `rot.boot.safeGraphics = false;`
removes it.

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

The installer suggests a scale for the built-in panel from its EDID size
and resolution (towards about 110 logical pixels per inch: 1.0, 1.25, 1.5,
1.75, 2.0 or 2.5), and sets none when the panel reports no size. EDID sizes
are treated as hints: some monitors report none or wrong ones.

## Fingerprint readers

fprintd is enabled only on machines with a USB reader that libfprint
supports: the installer compares the USB IDs it finds with the list
generated from the libfprint in Nixpkgs and then writes
`services.fprintd.enable = true;` to `rot.nix`. Enroll a finger with
`fprintd-enroll` or the desktop's user settings; login, sudo and the lock
screen then accept it. Without a supported reader nothing asks for one.

## Hotplug, docking and lids

Rot runs no hardware daemon. The kernel and udev handle device hotplug,
and the selected desktop handles output changes: Sway enables new outputs
and applies matching `output` rules; full desktops use their display
settings. Lid and docking behaviour is logind's (above); a desktop's own
power settings may take over while it runs. Hardware that was absent during
installation still works later, because drivers and firmware are not
trimmed to what was detected.

## nixos-hardware

Rot does not import [nixos-hardware](https://github.com/NixOS/nixos-hardware).
Its PC profiles mostly restate what NixOS and Rot already do (firmware,
microcode, power-profiles-daemon, `fstrim`), and some choose things Rot
leaves to the user (a kernel, TLP, a GPU mode). The machine-specific
remainder can be added in the host flake when a model needs it:

```nix
# /etc/nixos/flake.nix
inputs.nixos-hardware.url = "github:NixOS/nixos-hardware";
# ...
modules = [ ./configuration.nix ./hardware-configuration.nix ./rot.nix
            nixos-hardware.nixosModules.framework-13-7040-amd ];
```

If a profile enables TLP or auto-cpufreq, also set
`services.power-profiles-daemon.enable = false;`.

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

## Test matrix

What each kind of hardware exercises, and what has to be checked on a real
machine before a release. "Eval" is covered by `nix flake check` and the
reference configurations; the rest needs the hardware.

| Hardware | Rot code path | Check on the machine |
|---|---|---|
| Intel iGPU (Gen9+, Xe) | Mesa, i915/xe | desktop starts, video decode (`vainfo`), suspend/resume |
| AMD iGPU (Vega, RDNA2/3) | Mesa, amdgpu | as above, plus external display hotplug |
| AMD dGPU (Polaris, RDNA) | Mesa, amdgpu | Vulkan (`vulkaninfo --summary`), multi-monitor |
| AMD GCN 1/2 dGPU | radeon by default, installer note | desktop on radeon; `legacySupport` switch |
| NVIDIA Turing+ (RTX 20–50, GTX 16) | `nvidia = "open"`, stable branch | Wayland session, suspend/resume with video memory kept |
| NVIDIA Pascal/Maxwell/Volta | `nvidia = "proprietary"`, 580 branch | X11 and Wayland session, suspend |
| NVIDIA Kepler and older | nouveau | desktop starts, no driver offered |
| Intel + NVIDIA laptop | PRIME offload, fine-grained power | `nvidia-offload glxinfo -B`, dGPU suspended when idle (`cat /sys/bus/pci/devices/<id>/power/runtime_status`) |
| AMD + NVIDIA laptop | PRIME offload (`amdgpuBusId`) | as above |
| Intel/AMD hybrid | Mesa PRIME | `DRI_PRIME=1 glxinfo -B` |
| Wi-Fi: Intel iwlwifi, MediaTek mt7921/mt7922, Realtek rtw88/rtw89, Qualcomm ath11k/ath12k, Broadcom brcmfmac | linux-firmware | connect, suspend/resume, Bluetooth on the combo chip |
| 1080p laptop panel | no scale suggested | text size |
| HiDPI laptop panel (≥ 200 ppi) | scale 2 suggested for window managers | Sway/Hyprland output scale; full desktops' own scaling |
| Multi-monitor, mixed DPI | per-output compositor settings | hotplug, docking with lid closed |
| Fingerprint reader (Goodix, Synaptics, Elan) | fprintd via `rot.nix` | enroll, login, sudo |
| Thunderbolt dock / eGPU | bolt | authorization prompt, displays and Ethernet on the dock |
| Convertible | iio-sensor-proxy | rotation and ambient light in GNOME/Plasma |
| Secure Boot enabled | not supported by Rot's boot chain yet | firmware must have Secure Boot off; installer and system boot otherwise |
| "Safe graphics" entry | `nomodeset` boot entry | entry present, boots to a desktop on the framebuffer |
| MacBook Air M1 (`apple-j313`) | Asahi, profile | panel scale 2, speakers, Wi-Fi, suspend |
| MacBook Pro M1 13" (`apple-j293`) | Asahi, Touch Bar | tiny-dfr keys |
| Mac mini M1 (`apple-j274`) | Asahi, no panel | HDMI monitor |
| QEMU/KVM x86-64 and ARM64 | `vm` platform | `nix run .#vm`, image first start, guest agent (`virsh qemu-agent-command`) |
| macOS: QEMU with HVF, UTM (QEMU and Apple Virtualization) | `vm` platform, aarch64 image | boot, display, network |
| VirtualBox, VMware (UEFI) | `vm` platform, image as VDI/VMDK | boot on SATA/NVMe, VMSVGA display |
