# rot

Rot is an Arch Linux derivative. Arch, pacman and the Arch Wiki stay
authoritative. Rot adds a native Rust desktop and the tools to install,
update, roll back and remove it safely. Removing Rot leaves plain Arch.

## Goals

- **One coherent system.** The compositor (`rot-wm`), shell, toolkit
  (`rot-ui`) and every app share one design, one configuration model and one
  set of keyboard conventions.
- **Fast and light.** Zero idle CPU, no allocations on steady frames,
  pixel-exact layout at any scale.
- **Minimal defaults, deep customization.** Every component is configured
  through layered TOML with a schema, live reload and a Settings page.
- **Complete applications.** File manager, settings, monitor, software,
  launcher, clock, editor, image viewer, document reader, media player,
  calculator, calendar, passwords, fonts and colour, each at parity with the
  best of GNOME, KDE and XFCE.
- **Safe to live on.** Storage changes are planned, checked and recorded
  before they run. Snapshots and rollback are built in.
- **Hardware.** x86_64 (including NVIDIA hybrid) and ARM64, plus Apple
  Silicon through Asahi.

Status: alpha, under construction.

## Build

```sh
cargo build --release --workspace
ci/rot-dev.py packages                          # Arch packages from HEAD
sudo ci/rot-dev.py iso                          # live ISO (archiso)
ci/rot-dev.py vm up && ci/rot-dev.py vm install # disposable test VM
```

## Use the Rot repository on Arch

```sh
curl -fsSLO https://github.com/computatorium/rot/releases/download/repo-x86_64/rot.asc
sudo pacman-key --add rot.asc
sudo pacman-key --lsign-key 0EA51E4169CE1B0947C1E022A036365718FD545F
printf '\n[rot]\nServer = https://github.com/computatorium/rot/releases/download/repo-$arch\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu rot-keyring rot-cli
```

## License

Code GPL-3.0-or-later. Branding CC-BY-SA-4.0. Base16/Base24 schemes MIT.
