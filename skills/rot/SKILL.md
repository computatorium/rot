---
name: rot
description: Manage a Rot (NixOS) system safely - install or remove programs, change the desktop, theme, palette or application groups, update, roll back, diagnose problems and free disk space. Use whenever the user asks to change, fix, inspect or update this computer's software or configuration on Rot.
---

# Rot system management

Rot is NixOS with a small management command, `rot`. The configuration is the
host flake in `/etc/nixos`: `rot.json` holds Rot's own choices, the `.nix`
files everything else. Each change builds a new generation that becomes the
next-boot default; `--now` activates it at once; old generations stay
bootable.

Prefer the `rot` MCP server's tools when they are available; otherwise use
the `rot` command. Full rules: `/etc/rot/agents/AGENTS.md`. Reference:
`/etc/rot/schema.json` (options, rot.json keys, desktops, groups, palettes)
and `/run/current-system/sw/share/doc/rot/`.

## Procedure for any change

1. Inspect: `rot status` and `rot get` (MCP `status`, `get_settings`).
2. Find the exact names: `rot search <term>` for packages, `rot list
   desktops|themes|machines`, `rot group list`, `rot theme list`, the schema
   for `rot.*` options, `rot option <name>` for any NixOS option. Never
   guess a name.
3. Preview: the same command with `--dry-run` (MCP tools preview by
   default). Show the user what will change, including what must be
   downloaded or built.
4. With the user's approval, write: the command with `--no-apply` (MCP
   `write: true`), several edits in a row if needed.
5. Build once: `rot apply` (next boot) or `rot apply --now` (switch now).
6. Verify: `rot status`, `rot doctor`.
7. If something is wrong: `rot rollback` (add `--now` to switch back at once).

## Recipes

- Install a program: `rot search ripgrep`, then `rot install ripgrep
  --dry-run`, then `rot install ripgrep` (add `--now` to use it at once).
- Change the desktop: `rot list desktops`, `rot set desktop plasma
  --dry-run`, then without `--dry-run`. Groups that do not apply to the new
  desktop are reported.
- Turn on a group: `rot group list`, `rot group enable office --dry-run`.
- Palette and accent: `rot theme search nord`, `rot theme set nord --accent
  teal --dry-run`. `rot theme dark|light|toggle` switches only the user's
  session, at once, without a rebuild.
- Any other NixOS setting: edit `/etc/nixos/configuration.nix` or `rot.nix`
  (check the option with `rot option services.openssh.enable`), then
  `rot apply --dry-run` and `rot apply`.
- Update everything: `rot update --dry-run`, then `rot update`.
- Free space: `rot clean --dry-run`; delete only when the user agrees.
- Packages from other distributions: `rot pkg search arch spotify`, `rot pkg
  add arch:spotify --dry-run`.

## Never

- Edit `/nix/store`, `/run/current-system`, the system profiles or `/etc`
  outside `/etc/nixos`.
- Use `nix-env`, `nix profile install` or a manual `nixos-rebuild` for
  system software.
- Set an option in a `.nix` file that rot.json already sets.
- Type or store the user's password. When a step needs root and cannot ask,
  give the user the exact `rot` command to run.
- Run `rot clean` without the user's explicit consent.
