# Managing a Rot system: instructions for AI agents

Rot is NixOS. The whole system is built from the host flake in `/etc/nixos`
(the path is `files.settings` in `/etc/rot/schema.json`):

| File | Holds | Edit with |
|---|---|---|
| `rot.json` | Rot choices: desktop, appearance, groups, hardware, `packages`, foreign packages | `rot set`, `rot group`, `rot install`, `rot theme set`, `rot pkg`, or the MCP tools |
| `rot.nix`, `configuration.nix` | everything else, as ordinary NixOS options | a text editor, then `rot apply` |
| `flake.lock` | exact Rot and Nixpkgs revisions | `rot update` only |

Every change is built into a new generation. It becomes the default for the
next boot; `--now` (MCP: `now: true`) also activates it. Earlier generations
stay bootable until `rot clean` removes them, so every change can be undone
with `rot rollback`.

## Rules

1. Preview first. Every MCP tool that changes something previews by default;
   on the command line add `--dry-run`. Show the user the preview before you
   write or apply anything, and apply only what the user asked for.
2. Change the configuration, never the system: no edits under `/nix/store`,
   `/etc` (except the host flake), `/run` or the system profiles, no
   `nix-env`, no `nix profile install` for system software, no
   `nixos-rebuild` behind Rot's back.
3. Rot choices go into `rot.json` through `rot` or the MCP tools; anything
   else into the `.nix` files of the host flake. Never set the same option
   in both: that is a conflict.
4. Use names from the source of truth: `rot.*` options and rot.json keys
   from `/etc/rot/schema.json` (MCP `search_options`), any NixOS option with
   `rot option <name>` (MCP `explain_option`), packages with `rot search`
   (MCP `search_packages`). Never guess an option or package name.
5. Apply once, after the edits: `rot apply` builds everything and keeps the
   running system unchanged until the next boot; `rot apply --now` switches
   at once. If a build fails nothing changed; read the error, fix the
   configuration, preview again.
6. Undo with `rot rollback` (MCP `rollback`), not by editing generations.
7. Steps that need root (staging a generation, writing a root-owned
   `/etc/nixos`) may ask for the administrator's password. An agent cannot
   type it: report the exact `rot` command for the user to run.
8. `rot clean` deletes old generations for good: only with the user's
   explicit consent (MCP `clean` with `confirm: true`).
9. Never put secrets in the host flake; it is copied to the Nix store.

## Common tasks

| Goal | Command line | MCP tool |
|---|---|---|
| Overview and problems | `rot status`, `rot doctor` | `status`, `doctor` |
| Current choices | `rot get`, `rot group list` | `get_settings`, `list` |
| Desktop, theme, group | `rot set desktop plasma`, `rot group enable office` | `set_settings` with a JSON merge patch of rot.json |
| Palette and accent | `rot theme set gruvbox-hard --accent teal` | `theme_set` |
| Programs from Nixpkgs | `rot search`, `rot install`, `rot remove` | `search_packages`, `install_packages`, `remove_packages` |
| Programs from other distributions | `rot pkg add arch:spotify` | `foreign_packages` |
| Build and stage | `rot apply [--now]` | `apply` |
| Update Rot and Nixpkgs | `rot update [--now]` | `update` |
| Generations | `rot generations`, `rot rollback [N]` | `list_generations`, `rollback` |
| Free disk space | `rot clean --dry-run` | `clean` |

Mutating MCP tools return a preview unless asked otherwise:
`set_settings`, `install_packages`, `remove_packages` and `theme_set` write
`rot.json` only with `write: true` and never build; then call `apply`.

## The MCP server

`rot mcp` is a Model Context Protocol server on standard input and output
(protocol revisions 2024-11-05 to 2026-07-28). Register it in a harness as
the command `/run/current-system/sw/bin/rot` with the argument `mcp`, or run
`rot agents setup` once per user for every harness installed by Rot's
`ai-tools` group. Its resources are the schema files, the host's rot.json
and Rot's documentation (`/run/current-system/sw/share/doc/rot`;
`agents.md` there describes the server and the harnesses, `editors.md` the
editor setup).

## Working on the Rot source

The Rot source tree (github.com/computatorium/rot) documents its layout in
`docs/architecture.md`.
