# Rot architecture contract

Rot is an Arch Linux derivative. pacman, `/etc`, systemd and the Arch Wiki
remain authoritative; Rot adds packages, a repository, profiles, a native
desktop and management tools on top. Nothing in Rot replaces the package
database or hides Arch behind an abstraction.

This file is the one internal contract. Change it in the same commit as the
code that changes a boundary.

## Workspace

| Path | Kind | Owns | May depend on |
|---|---|---|---|
| `crates/rot-sys` | lib | process spawning (argv only, never a shell), cancellation, atomic writes, locks, secrets, hardware discovery (`hw`) | std, libc, signal-hook |
| `crates/rot-core` | lib | config schema + migrations, package/profile catalog, portable profiles, pacman queries, system actions | rot-sys, serde, toml |
| `crates/rot-storage` | lib | storage discovery, **pure** planning, plan digests, revalidation, command generation, installation receipts, privileged executor | rot-sys, serde |
| `crates/rot-theme` | lib | semantic design tokens, palettes, Base16/24 import, outward theme rendering | serde, toml |
| `crates/rot-layout` | lib | pure, deterministic window layout geometry | std only |
| `apps/rot` | bin | `rot` CLI | rot-core, rot-sys, rot-storage, rot-theme |
| `arch/` | data | catalog, PKGBUILDs, profiles, archiso, pacman config | — |
| `themes/` | data | outward theme templates (`*.in`), Base16/24 scheme collection | — |
| `assets/` | data | branding, artwork | — |

Hard rules:

- Headless crates (`rot-sys`, `rot-core`, `rot-storage`, `rot-theme`,
  `rot-layout`) never depend on graphics, Wayland, Smithay or a TUI library.
- `rot-layout` has no I/O, no clock, no randomness, no global state.
- Every external program runs through `rot_sys::process::Cmd`: absolute path,
  argument vector, secrets only on stdin.
- No async runtime in headless crates. Threads and channels where needed.
- Errors: `anyhow` in binaries and orchestration code; typed enums where a
  caller branches on the cause (validation, planning refusals).

## Paths

| Path | Contents |
|---|---|
| `~/.config/rot/rot.toml` | user settings (appearance, desktop, keybindings, …) |
| `/etc/rot/rot.toml` | machine defaults; user file overrides key by key |
| `/usr/share/rot/catalog.toml` | package catalog (installed by `rot-data`) |
| `/usr/share/rot/themes/` | palettes, templates |
| `/var/lib/rot/receipt.toml` | installation receipt (non-secret) |
| `~/.local/state/rot/` | generated per-user theme outputs, history |

## Configuration (`rot_core::config`)

TOML. Every file carries `schema = N`. Loading is parse → migrate to the
current schema → validate → swap; a failure keeps the last known good value
and returns diagnostics with the key path. Writes are atomic
(`rot_sys::fsutil::atomic_write`). Unknown keys are errors, not silently
ignored. Machine (`/etc`) and user layers merge per key; the user wins.

## Catalog (`arch/catalog.toml`, `rot_core::catalog`)

The single source for installer selections, profile manifests, package
groups, Software recommendations and generated `arch/profiles/*.packages`.

- `[[category]]` id, name.
- `[[group]]` id, name, category, description, `packages` (Arch package
  names), `aur` (optional AUR names, never installed implicitly),
  `platforms` (`pc`, `arm64`, `apple-silicon`; absent = all),
  `requires_multilib`.
- `[[profile]]` id (`bare`, `console`, `minimal`, `standard`, `workstation`,
  `gaming`, `custom`), `groups` (defaults; each individually deselectable).
- `[[desktop]]` id, name, session, display (`wayland`/`x11`/`none`),
  `packages`, `login` (greeter).

Validation (unit-tested): ids unique; every referenced id exists; package
names match Arch's naming rules; no package listed in two groups of the same
profile with conflicting platform rules.

## Portable profiles (`rot_core::profile`)

A profile is a directory or `.tar` containing `profile.toml` (schema,
selected groups, extra packages, desktop, theme) plus copied config trees
under `config/`. Machine state (hardware ids, disk ids, secrets, hostname)
is never exported. Import is: read → validate → diff against the system →
show preview → apply only on confirmation.

## Storage safety (`rot_storage`)

1. **Discover** — `lsblk --json --bytes` + read-only inspections into a
   `Snapshot`. Unprivileged where possible.
2. **Plan** — `plan(&Request, &Snapshot) -> Result<Plan, Refusal>`; pure,
   no I/O, deterministic. Refuses ambiguous/unsafe layouts (mounted, held,
   LUKS/LVM/RAID members, BitLocker, Windows hibernation/Fast Startup
   markers, APFS mutation, dirty filesystems, unknown partition tables).
3. **Digest** — `Plan::digest()`: SHA-256 over a canonical serialization
   including every device's stable identity (WWN/serial/PTUUID/size/sector
   sizes). Confirmation is bound to this digest; any change invalidates it.
4. **Revalidate** — immediately before execution, rediscover and verify
   identities, mount state and the digest.
5. **Execute** — ordered argv steps (`sfdisk`, `cryptsetup`, `mkfs.*`,
   `btrfs`, `mount`), structured log, stop on first failure with the
   recovery note for that step.
6. **Receipt** — `receipt.toml` (schema-versioned): Rot-owned partitions
   (PARTUUID), subvolumes, ESP paths written, bootloader entries, packages.
   Uninstallation deletes only what the receipt names *and* rediscovery
   confirms.

Shared ESP contents, Windows/macOS boot and recovery data, and unrelated
partitions are never written. Execution is not release-ready until an
independent review of this path is recorded under "Status".

## Theme tokens (`rot_theme`)

`Palette` = named colours for `dark` and `light` variants. `Tokens` = the
semantic roles every consumer reads: `background surface raised sunken
text muted separator unfocused focused accent selection selection_text
urgent urgent_text warning warning_text success success_text info
info_text bevel_light bevel_dark` + `ansi[16]` + typography (`font`,
`mono_font`, `size`) + density and motion parameters. Selection defaults to
monochrome inversion; the accent (muted cherry blossom) marks focus only.
Templates use `@role@` substitution (camelCase, `hexRole` = without `#`).

## Layout (`rot_layout`)

Pure window-management semantics and geometry; `rot-wm` holds surfaces and
calls in. No I/O, clock, randomness or globals; std only (`serde` derives
behind the optional `serde` feature for config/IPC types).

- Geometry: logical `Rect` (f64), physical `PxRect` (i32). `snap` rounds
  edges, never sizes, so a logical edge shared by two rects lands on one
  pixel at any scale.
- Auto layouts (`Layout` enum: master-stack left/right/top/bottom,
  centered master, grid, columns, rows, monocle, dwindle, spiral, deck):
  partition the area (after the outer gap) into cells with bit-identical
  shared edges, then inset each inner side by half the inner gap. In pixels
  the inner gap is rounded once and split ceil/floor between neighbours, so
  every gap is exactly `round(gap * scale)` px and tiles + gaps fill the
  area exactly. Smart gaps: none when one window is shown (always in
  monocle).
- Manual `Tree` (i3/sway): weighted splits, tabbed, stacked; insert after
  focus, remove collapses single-child containers on the path, directional
  move (swap / lift out / wrap root), split, resize. Tab/stack headers are
  returned separately and attach to their content without a gap.
- `State`: workspaces are tags (dwm/awesome). Each output owns up to 32
  tags (name, `LayoutMode::Auto(Layout)` or `Tree`, params); a window has
  one output and a tag mask and is shown when the mask meets the output's
  visible tags (or it is sticky / a shown scratchpad). The output's layout
  is its *primary* tag's (last selected). Outputs sharing a group id switch
  tags together. Focus = most recently focused shown window on the focused
  output (per-window serials, so MRU fallback is implicit).
  `State::arrange()` returns one `Placement` per window: logical global
  rect, output-local physical rect, visible, floating, fullscreen, z.
- Rules: all matching rules apply in order, later set fields override
  earlier ones; `default_rules()` (dialogs, utility, transients float
  centred) go first. Patterns: `exact`, `prefix*`, `*suffix`,
  `*contains*`, `*`.

## Packages

Split Arch packages from one `PKGBUILD` in `arch/pkgbuilds/rot`:
`rot-cli` (the `rot` binary; no GUI deps), `rot-data` (catalog, templates,
palettes), `rot-branding` (logos, artwork), `rot-meta-*` (profile
metapackages that only depend). Installing themes never pulls the
compositor; removing Rot packages leaves a conventional Arch system.

## Status

Levels: implemented → compiled → unit-tested → packaged → runtime-tested →
hardware-verified → release-ready. Only claim what is recorded here.

| Component | Level | Notes |
|---|---|---|
| rot-sys | compiled | salvaged from the NixOS-era crate |
| rot-theme | unit-tested | Rgba/WCAG, palettes (`rot`, `rot-contrast`), Base16/24 import (all 386 schemes meet contrast minimums; 11 with a non-subtle base01 get a derived surface), template renderer, all `themes/templates/*.in` render |
| rot-layout | unit-tested | geometry + snapping (all 12 layout variants × n 1..12 × scales 1–3 fill exactly), manual trees, tag/output/focus state, rules, floating placement; not yet driven by a compositor |
