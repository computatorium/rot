# Rot in a plain NixOS configuration

Rot is a set of ordinary NixOS modules. `rot.lib.mkSystem`, which the
installer and the host template use, is only a convenience around
`nixpkgs.lib.nixosSystem`. Any NixOS flake can import Rot instead, and a Rot
host can stop using Rot without a reinstall.

## Importing Rot

```nix
{
  inputs = {
    rot.url = "github:OWNER/rot";        # the published Rot repository
    nixpkgs.follows = "rot/nixpkgs";     # the Nixpkgs Rot was tested with
  };

  outputs =
    { self, nixpkgs, rot, ... }:
    {
      nixosConfigurations.workstation = nixpkgs.lib.nixosSystem {
        modules = [
          rot.nixosModules.default
          ./configuration.nix
          ./hardware-configuration.nix
          {
            nixpkgs.hostPlatform = "x86_64-linux";
            rot.desktop = "plasma";
          }
        ];
      };
    };
}
```

`rot.nixosModules.default` brings all of Rot: the options under `rot`, the
desktop profiles, groups, appearance, platform support (including the
Apple Silicon modules, which stay off on PCs) and the `rot` command. Nothing
else is required, and every Rot option has a default:

| Option | Default |
|---|---|
| `rot.platform` | `"apple-silicon"` on aarch64-linux, otherwise `"pc"` (from the host platform). Rot supports only x86_64-linux PCs with UEFI and Apple Silicon Macs; other systems fail an assertion. |
| `rot.desktop` | `"sway"` |
| `rot.groups.<id>.enable` | the chosen desktop's defaults |
| `rot.appearance.*`, `rot.boot.splash`, `rot.hardware.*` | see `docs/architecture.md`, "Options" |
| `rot.host.name` | `networking.hostName` |
| `rot.host.flake` | `"/etc/nixos"` |
| `rot.host.source` | `null` |
| `rot.settingsFile` | `<rot.host.source>/rot.json` if that file exists, otherwise `null` |

Keep `nixpkgs.follows = "rot/nixpkgs"`: each Rot release is built and tested
against one Nixpkgs revision, and its binary cache covers exactly that
revision. Pointing Rot at another Nixpkgs (`rot.inputs.nixpkgs.follows =
"nixpkgs"`) may evaluate, but it is untested and builds more from source.

### Your settings and Rot's

Rot's modules set upstream options mostly as defaults (`lib.mkDefault`), so
a value in your own configuration wins. Where both set the same option at
normal priority, the build fails with a conflict that names both files; set
it with `lib.mkForce` in your configuration if yours must win, or use the
Rot option that covers it. `rot option <name>` (or `nixos-option`) shows
where any option is declared and defined.

### The `rot` command and rot.json

The `rot` command works on such a configuration too, under three
conditions:

- the `nixosConfigurations` attribute equals `rot.host.name` (by default
  `networking.hostName`); `rot` builds `nixosConfigurations."<name>"`;
- the flake lives in `rot.host.flake` (`/etc/nixos` by default), or you pass
  `--flake DIR` each time;
- for `rot status`, `rot set`, `rot group` and `rot pkg`, the configuration
  records its source: `rot.host.source = self.outPath;`. Each generation then
  links the exact source it was built from, and Rot reads `rot.json` from
  that source.

rot.json is optional. Without a source, point Rot at the file directly:

```nix
rot.settingsFile = ./rot.json;
```

Its keys mirror the options (`{ "desktop": "plasma", "groups": { "office":
{ "enable": true } } }` sets `rot.desktop` and
`rot.groups.office.enable`); `docs/using-rot.md` describes them. A value set
both in rot.json and in Nix is a conflict, so keep each one in one place.
Set `rot.settingsFile = null;` to ignore a rot.json in the source. In a Git
repository, Nix sees only tracked files: `git add rot.json`.

## Leaving Rot without reinstalling

A Rot host is a NixOS host, and its file systems, users and data are plain
NixOS configuration. Leaving Rot means replacing the Rot options with the
upstream options they stand for, building, and booting the result. The Rot
generations stay in the boot menu until you collect them, so each step can
be rolled back.

1. **Write down what Rot chose.** `rot get` and `rot group list` show the
   effective settings; `/etc/rot/release.json` records them as well.
2. **Translate them into plain options**, in `configuration.nix`:

   | Rot setting | Plain NixOS |
   |---|---|
   | `desktop` `plasma` | `services.desktopManager.plasma6.enable = true;` `services.displayManager.sddm.enable = true;` |
   | `desktop` `gnome` | `services.desktopManager.gnome.enable = true;` `services.displayManager.gdm.enable = true;` |
   | `desktop` `xfce` | `services.xserver.enable = true;` `services.xserver.desktopManager.xfce.enable = true;` `services.xserver.displayManager.lightdm.enable = true;` |
   | `desktop` `sway` | `programs.sway.enable = true;` plus a login manager of your choice |
   | other desktops | the upstream options in Rot's `modules/desktops/<id>.nix` |
   | `boot.splash` | `boot.plymouth.enable` |
   | `hardware.nvidia` `open` / `proprietary` | `services.xserver.videoDrivers = [ "nvidia" ];` `hardware.nvidia.open = true;` (or `false`) |
   | `hardware.laptop` `on` | `services.power-profiles-daemon.enable = true;` `services.upower.enable = true;` |
   | `hardware.machine` (Apple Silicon) | keep importing `nixos-apple-silicon`'s `apple-silicon-support` module and its `hardware.asahi.*` options |
   | `groups.<id>.enable` | the packages and services in Rot's `modules/groups/<id>.nix`, added to `environment.systemPackages`, `programs.*` and `services.*` |
   | `appearance.*` | Rot's own themes; choose upstream themes in your desktop instead |
   | `foreign.packages` | `virtualisation.podman.enable = true;` and `pkgs.distrobox`, managing the containers yourself; existing `rot-<distro>` containers keep working with `distrobox enter` |

   `rot option <upstream option>` lists the files that define an option, so
   `rot option services.displayManager.sddm.enable` shows whether Rot set it.
   Rot's sources for your release are in the store; `rot option rot.desktop`
   prints their location under "Declared".
3. **Keep booting the same way.** Rot uses systemd-boot on both platforms:
   `boot.loader.systemd-boot.enable = true;` and, on PCs,
   `boot.loader.efi.canTouchEfiVariables = true;`. Keep
   `system.stateVersion` unchanged.
4. **Switch the inputs.** In `flake.nix`, replace the `rot` input with
   Nixpkgs itself (`nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";`, the
   release Rot used), replace `rot.lib.mkSystem { … }` with
   `nixpkgs.lib.nixosSystem { modules = [ … ]; }`, set
   `nixpkgs.hostPlatform`, and remove `rot.json`, `rot.nix` and their
   entries. Run `nix flake lock`.
5. **Build and boot.** `sudo nixos-rebuild boot --flake /etc/nixos#<host>`,
   then reboot. If something is missing, pick the previous generation in the
   boot menu, fix the configuration and build again.

Rot uses Lix as the Nix implementation; without Rot, `nix.package` returns
to the NixOS default. Both read the same store and profiles.
