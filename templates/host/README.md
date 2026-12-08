# Rot host configuration

This directory is an ordinary NixOS flake for one machine, normally kept in
`/etc/nixos`. `rot-install` generates exactly this layout during
installation, filled in with the choices made in the installer. Use this
template for a manual installation:

```sh
sudo mkdir -p /mnt/etc/nixos && cd /mnt/etc/nixos
sudo nix flake init -t <rot-flake>#host
```

| File | Contents | Owner |
|---|---|---|
| `flake.nix` | Inputs (Rot release, Nixpkgs following it) and `nixosConfigurations.<host>` | you; rarely edited |
| `configuration.nix` | Host name, locale, keyboard, time zone, users, boot menu timeout, `system.stateVersion` | you |
| `rot.json` | Explicit Rot choices: desktop, groups, appearance, hardware, packages from other distributions | you, through `rot set`, `rot group`, `rot pkg` or `rot edit rot` |
| `rot.nix` | Rot options written in Nix that `rot.json` does not hold (display scale, …) | you |
| `hardware-configuration.nix` | Hardware scan and file systems | generated, then yours |
| `flake.lock` | Locked inputs, created by `nix flake lock` | `nix flake lock`, then `rot update` |

## Values to change

1. **`flake.nix`**
   - `rot.url`: the published Rot repository (`github:<owner>/rot`, optionally
     with a release branch or tag). The template contains the placeholder
     `OWNER`, which does not resolve; locking fails until it is replaced.
   - `system` and `platform`: `"x86_64-linux"` / `"pc"` for an x86-64 UEFI
     PC, `"aarch64-linux"` / `"apple-silicon"` for an Apple Silicon Mac.
   - The host name, in three places that must agree: the attribute
     `nixosConfigurations."<name>"`, `hostName = "<name>"`, and
     `networking.hostName` in `configuration.nix`.
2. **`configuration.nix`**: time zone, locale, console keymap and XKB layout,
   the administrator account (`users.users.<name>`, keep the `wheel` and
   `networkmanager` groups), optional autologin, and `system.stateVersion`
   (keep the value the system was first installed with).
3. **`rot.json`**: the desktop profile (`"desktop"`), and only the groups,
   appearance and hardware choices you want to differ from the defaults.
   On a known Mac, set the machine profile, for example
   `{ "desktop": "sway", "hardware": { "machine": "apple-j293" } }` for the
   13-inch M1 MacBook Pro. After installation, `rot set` and `rot group`
   edit this file for you and check every value; `rot list desktops`,
   `rot list themes` and `rot list machines` show the choices. The keys and
   their meaning are those of the `rot` options with the same path
   (`hardware.machine` is `rot.hardware.machine`).
4. **`hardware-configuration.nix`**: replace the detection part with the
   output of `nixos-generate-config --no-filesystems --show-hardware-config`
   and point `fileSystems` at your root and EFI system partitions, preferably
   by UUID. On Apple Silicon, the ESP is the one the Asahi installer created
   for this installation; never reformat it.

No password or other secret belongs in any of these files. Set passwords with
`passwd` after installation (`nixos-install` asks for the root password;
`nixos-enter --root /mnt -c 'passwd <user>'` sets the user's).

## Using it

```sh
cd /etc/nixos
nix flake lock                                   # first time only
sudo nixos-rebuild boot --flake /etc/nixos#rot   # or: rot apply
```

If `/etc/nixos` is a Git repository, Nix only sees files that Git tracks:
`git add` new files before building (including `rot.json`).

`rot update` updates only the `rot` input (Nixpkgs follows it), builds the
result and prepares it for the next boot. `rot rollback` prepares a previous
generation. Plain `nix flake` commands and `nixos-rebuild` keep working; Rot
adds conveniences, not a requirement.

Temporary software: `nix shell nixpkgs#<package>` or `nix run nixpkgs#<package>`
(using the release's pinned Nixpkgs). Permanent software:
`environment.systemPackages` in `configuration.nix`, or a Rot group
(`rot group enable <group>`). `rot option <name>` explains any NixOS
option of this host, with its value and where it is set.
