# rot

An Arch Linux derivative: Arch, pacman and the Arch Wiki stay authoritative;
Rot adds a curated package catalog, hardware-aware installation, a coherent
look, safe system management and (in progress) a native Rust desktop.

Rot is **under construction**. What exists today is real and tested at the
level stated in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#status); nothing
here is release-ready yet.

## What works now

- `rot` — system management on any Arch install: `status`, `doctor`,
  `hardware`, `news`, `update` (shows Arch news first, never partial
  upgrades), `search/add/remove/list/info/clean/orphans`, catalog `group`s
  and `desktop`s, layered `config`, portable `profile`s, `theme`s.
- A package catalog for x86_64, generic ARM64 and Apple Silicon (Asahi),
  verified weekly against the Arch, Arch Linux ARM, asahi-alarm and AUR
  databases.
- Hardware rules as data: NVIDIA generations, hybrid graphics, Apple SoC
  support status.
- Palettes and themes for foot, fuzzel, sway, i3, niri, hyprland, mako and
  more, from one token model; 300+ Base16/Base24 schemes importable.
- A sandboxed, opt-in update-discovery timer.

In progress: the storage engine and installer, the `rot-wm` compositor, the
native UI toolkit and application suite, the Rot package repository.

## Build

```sh
cargo build --release -p rot          # the CLI
ci/rot-dev.py packages                # Arch packages from HEAD (unprivileged)
sudo ci/rot-dev.py iso                 # live ISO (needs archiso; builds as root)
ci/rot-dev.py vm up && ci/rot-dev.py vm install   # disposable test VM
```

Checks run by CI: `cargo fmt --check`, `cargo clippy -D warnings`,
`cargo test`, `mypy --strict ci/*.py`, `actionlint`, and
`ci/rot-dev.py check-catalog` against the live repositories and
`ci/rot-dev.py check-gaps`.

## Try the CLI on Arch

```sh
ci/rot-dev.py packages && sudo pacman -U target/pkg/rot/rot-{cli,data,branding}-*.pkg.tar.zst
rot status && rot doctor && rot hardware
```

Removing the packages (`sudo pacman -R rot-cli rot-data rot-branding`)
leaves a plain Arch system.

## Use the Rot repository on an existing Arch system

Once published (GitHub Releases), trust the key once, then install as usual:

```sh
curl -fsSLO https://github.com/computatorium/rot/releases/download/repo-x86_64/rot.asc
sudo pacman-key --add rot.asc
sudo pacman-key --lsign-key 0EA51E4169CE1B0947C1E022A036365718FD545F
printf '\n[rot]\nServer = https://github.com/computatorium/rot/releases/download/repo-$arch\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu rot-keyring rot-cli
```

## License

Code GPL-3.0-or-later; branding CC-BY-SA-4.0; Base16/Base24 schemes MIT
(tinted-theming).
