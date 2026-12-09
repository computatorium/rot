# Rot architecture contract

Rot is an Arch Linux derivative. pacman, `/etc`, systemd and the Arch Wiki
remain authoritative; Rot adds packages, a repository, profiles, a native
desktop and management tools on top. Nothing in Rot replaces the package
database or hides Arch behind an abstraction.

This file is the one internal contract. Change it in the same commit as the
code that changes a boundary.

## Principles

1. **Value add, never a fork.** Arch packages, pacman, systemd, mkinitcpio
   and the Arch Wiki work unchanged. Rot never rebuilds or patches an Arch
   package to change behaviour; it configures through supported drop-ins
   (`/etc/*.d/`, `/usr/lib/*.d/`, pacman hooks, systemd presets).
2. **Everything is a package.** Every file Rot puts on a system is owned
   by a pacman package or created by an explicit, logged user action. No
   curl-to-shell, no scripts that copy dotfiles, no unowned files in
   `/usr`. Removing Rot's packages leaves a working, conventional Arch.
3. **Lifecycle-safe.** Install, update, change and uninstall are each
   validated, previewed and atomic where the underlying tool allows. No
   partial upgrades. User files are never overwritten (backups get unique
   names); destructive storage actions follow "Storage safety".
4. **Data over code.** Facts that change with Arch or hardware live in
   data shipped by `rot-data` (package catalog, repositories, platform
   groups, palettes, templates, and hardware rules), not in compiled code,
   so the system keeps working for years through data updates.
5. **One implementation per concern.** The CLI, installer, Settings,
   Software and Monitor call the same library functions.
6. **Verified claims.** Catalog names are checked against the real Arch,
   Arch Linux ARM, asahi-alarm and AUR databases (`ci/rot-dev.py check-catalog`).
   Status below only records what was actually built or tested.

Target hardware: x86_64 PCs (incl. NVIDIA + Intel), generic ARM64 (Arch
Linux ARM), and Apple Silicon through the Asahi stack (asahi-alarm
repository: linux-asahi, m1n1/U-Boot, asahi-audio + speakersafetyd,
firmware extraction, FEX/muvm gaming).

## Conventions (every Rot component)

Rot's compositor, shell, toolkit, applications and CLI behave as one
system. New code follows these; deviations need a recorded reason.

- **Keys.** `Super` belongs to the compositor (window, tag, output and
  session actions; Sway/i3 conventions). Applications use the standard
  `Ctrl` shortcuts (Ctrl+Q quit, Ctrl+W close tab/document, Ctrl+, settings,
  F1 help, F2 rename, F5 refresh, Ctrl+F find, Esc cancels). Every binding
  in every component is rebindable in its config file.
- **Configuration.** One TOML file per component under `~/.config/rot/`
  (`rot.toml`, `wm.toml`, `shell.toml`, `<app>.toml`), layered over
  `/etc/rot/` and compiled-in defaults shipped as
  `/usr/share/rot/<name>.toml`, loaded with `rot_core::config::load_component`:
  schema version, migrations, unknown keys rejected, invalid reloads keep
  the last good value and report `file: key: message`. Appearance always
  comes from `rot.toml [appearance]` via `rot-theme` tokens — no component
  defines its own colours, fonts, spacing or motion.
- **IPC.** Unix socket in `$XDG_RUNTIME_DIR`, newline-delimited JSON,
  `{"v":1,…}` versioned, 64 KiB message limit, peer uid checked, bounded
  per-client queues, `request`/`event` vocabulary as in `rot-wm`.
- **Look.** Rectangular, flat surfaces; 1 px precision bevels on
  interactive controls; selection = monochrome inversion; the accent marks
  focus only; no blur, rounding, shadows or decorative animation; motion
  ≤ ~90 ms and fully disableable (`appearance.motion = false`).
- **Errors.** Say what failed, why, and what to do, in one or two lines;
  never a bare stack trace. Destructive actions show exactly what changes
  and require explicit confirmation.
- **CLIs.** `--json` for structured output; exit 0 success, 1 failure, 2
  usage/diagnosed error; no prompts without a terminal.
- **Performance.** Event-driven; no polling or redraw without damage;
  bounded caches; work off the input/render thread.
- **Settings placement.** An application's own preferences live inside
  that application (Edit › Preferences or Ctrl+,) and in `<app>.toml`.
  System-wide settings (appearance, displays, input, network, sound,
  power, users, storage, updates, login, default applications, keyboard
  shortcuts of the compositor) live only in Rot Settings, organized by
  category with search. No setting has two homes; cross-links open the
  owning place.
- **Pixel exactness by construction.** Layout runs in logical units and
  snaps shared edges (never sizes) to physical pixels; text is shaped and
  rasterized at physical size; borders and bevels are whole physical
  pixels. Correctness is enforced by layout and render tests that check
  exact pixel values in code, not by screenshots.
- **Unfinished work** is never a silent stub. Code that knowingly lacks
  something carries `ROT-GAP(<id>)` in a comment at the exact place, and
  the id is listed in the Gaps table under Status. `ci/rot-dev.py check-gaps`
  fails when a marker and the table disagree.

## Tooling

All repository tooling is one typed Python program, `ci/rot-dev.py`
(`mypy --strict`, stdlib only): packages, ISO, VM, catalog check, gap
check. No shell scripts outside PKGBUILDs (bash by makepkg's definition).
It deletes only inside `target/`, refuses to run as root unless a
subcommand requires it, and fails loudly on every error.

## Workspace

| Path | Kind | Owns | May depend on |
|---|---|---|---|
| `crates/rot-sys` | lib | process spawning (argv only, never a shell), cancellation, atomic writes, locks, secrets, hardware discovery (`hw`) | std, libc, signal-hook |
| `crates/rot-core` | lib | config schema + migrations, package/profile catalog, portable profiles, pacman queries, system actions | rot-sys, serde, toml |
| `crates/rot-storage` | lib | storage discovery, **pure** planning, plan digests, revalidation, command generation, installation receipts, privileged executor | rot-sys, libc, serde, serde_json, toml, sha2, thiserror |
| `crates/rot-theme` | lib | semantic design tokens, palettes, Base16/24 import, outward theme rendering | serde, toml |
| `crates/rot-layout` | lib | pure window-management core: geometry, layouts, trees, tags/workspaces, focus, rules, floating | std (serde optional) |
| `crates/rot-install` | lib | installer configuration + validation, generated system files, ordered post-storage steps (pacstrap, configuration, boot loader, services, receipt), live-system facts | rot-core, rot-storage, rot-sys, serde, toml |
| `apps/rot` | bin | `rot` CLI | rot-core, rot-sys, rot-storage, rot-theme |
| `apps/rot-wm` | bin | Wayland compositor (`rot-wm`, `rot-wm msg`) | rot-core, rot-sys, rot-theme, rot-layout, smithay, calloop, tracing |
| `apps/rot-install` | bin | `rot-install`: ratatui TUI, `--config` unattended, `--dry-run`, `--firstboot`, `--list-disks` | rot-install, rot-storage, rot-core, rot-sys, ratatui |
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
- `[[repository]]` id, name, platforms, servers, keyring, `first`,
  `replaces_arch` (Arch Linux ARM serves core/extra itself).
- groups may restrict single packages with `only = { pkg = ["pc"] }`.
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
   markers on any disk it writes, APFS mutation, dirty filesystems, unknown
   partition tables, PARTUUIDs it uses that occur twice anywhere (cloned
   disks), and new identifiers that already exist). Kernels go on an ESP
   only when it belongs to this installation (created by Rot, or the
   dedicated Asahi ESP); a reused ESP is mounted at /efi.
3. **Digest** — `Plan::digest()`: SHA-256 over a canonical serialization
   including every device's stable identity (WWN/serial/PTUUID/size/sector
   sizes). Confirmation is bound to this digest; any change invalidates it.
4. **Revalidate** — immediately before execution, rediscover and verify
   identities, mount state and the digest.
5. **Execute** — as root only (no sudo); ordered argv steps (`sfdisk`,
   `cryptsetup`, `mkfs.*`, `btrfs`, `mount`) via `run_steps`, which later
   installation phases reuse; existing partitions are addressed by kernel
   path and verified (sysfs + `blkid -p`: disk, PARTUUID, number, position)
   right before each step; secrets by name on stdin only; structured log;
   stop on first failure with the recovery note for that step.
6. **Receipt** — `receipt.toml` (schema-versioned): Rot-owned partitions
   (PARTUUID + disk identity, PTUUID, start, size, file-system/LUKS id),
   subvolumes, ESP paths written (only under `EFI/rot/`, `loader/entries/rot*`),
   bootloader entries, packages.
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

## Platforms and installation media

| Platform | Medium | Path |
|---|---|---|
| x86_64 PC (UEFI; BIOS for Erase only) | archiso live ISO (`ci/rot-dev.py iso`, overlay on releng) | boot ISO → `rot-install` (TUI; GUI later) → pacstrap + `rot-install` system steps → systemd-boot (UEFI) / GRUB (BIOS) |
| Generic ARM64 (UEFI or U-Boot) | Arch Linux ARM base + Rot repo | UEFI boards use the same `rot-install` flow with the `kernel-arm64` group; DeviceTree/U-Boot boards install ALARM's board image first, then `rot profile apply` |
| Apple Silicon (M1/M2 families) | **upstream asahi-installer** with Rot's own `installer_data.json` | run from macOS (`curl … \| sh`, the Asahi way): it resizes APFS from macOS, installs m1n1 + U-Boot and the stub/ESP, then lays down a Rot root image (pacstrap from asahi-alarm + ALARM + Rot repos, built in an aarch64 VM). First boot runs `rot-install --firstboot` (user, locale, profile, groups). Rot never mutates APFS from Linux; storage mode `AppleFree` only fills space the Asahi installer left. |

Apple Silicon images are separate artifacts from generic ARM64 media. SoC
support follows `arch/hardware.toml` (Asahi supports M1/M2; M3+ refused).

## Native platform (`rot-text`, `rot-ui`)

Decided stack — one implementation per concern, no overlapping stacks:

| Concern | Choice | Why |
|---|---|---|
| Font discovery + fallback | `fontique` (Fontconfig backend) | honours the system Fontconfig configuration Rot generates |
| Shaping, bidi, line breaking, layout | `parley` | HarfBuzz-compatible shaping (harfrust), ICU4X segmentation, reusable layout contexts |
| Glyph rasterization | `swash` scaler (hinting, grayscale + subpixel) | hinting matters at 14 px on 1× panels; per-monitor subpixel policy |
| 2D painting | `tiny-skia` into shared-memory buffers | no GPU requirement, small memory, damage-limited repaint |
| Windows, input, layer surfaces | `smithay-client-toolkit` + `calloop` | Wayland-native, same event model as the compositor |
| Accessibility | AccessKit → AT-SPI | standard Linux screen readers (Orca) |

### Component library scope (`rot-ui`)

Complete enough that every planned application is built from it without
local widget forks; each component separates behaviour, layout, style and
drawing so apps customize appearance per instance or per app without
reimplementing behaviour:

- Structure: window, layer surface, dialog (modal/modeless), popover,
  tooltip, split pane, tabs, stack/pages, scroll area, docking/splitting,
  grid and flex layout, group box, expander, separator.
- Commands: menu bar, menus and submenus with accelerators, context
  menus, searchable command palette, toolbar (configurable), status bar,
  button, toggle/icon/split/menu buttons, keyboard shortcut registry.
- Input: single- and multi-line text (undo/redo, selection, IME,
  clipboard, find/replace), search field, number spin box, slider, range,
  checkbox, radio, switch, combo/dropdown with search, date/time, colour,
  font and file pickers (portal-aware), key-binding capture.
- Data: virtualized list, tree, table (sortable, resizable, editable
  columns), icon grid, breadcrumbs, progress (determinate/indeterminate),
  level meters, sparklines and charts for system data, rich text view,
  code editor (syntax highlighting, LSP-ready), image view with zoom/pan,
  canvas for custom drawing.
- Feedback: notifications, inline banners, empty/error states,
  confirmation dialogs that name exactly what changes.
- Cross-cutting: focus and keyboard navigation everywhere, drag and drop,
  accessibility (AT-SPI), density presets, theme and per-app style
  overrides, animation off-switch, right-to-left layout.

### Application suite parity targets

| App | Parity with |
|---|---|
| Rot Settings | GNOME Settings + KDE System Settings (scope), Xfce Settings Manager (speed) |
| Rot Explorer | Dolphin / Thunar / Nautilus (+ archives, disk usage, partitions via rot-storage) |
| Rot Software | GNOME Software / Discover / Pamac, on pacman + paru + Flatpak |
| Rot Monitor | KSysGuard / GNOME System Monitor / Mission Center (+ journal, services) |
| Rot Editor | Kate / Geany / gedit; Sticky shares its text engine |
| Rot Image | gThumb / Gwenview / nomacs viewing + Pinta/KolourPaint editing + scriptable CLI |
| Rot Reader | Okular / Evince / Papers (MuPDF backend) |
| Rot Media | Celluloid / Haruna / Elisa (mpv backend) |
| Rot Calculate | Qalculate! / Numbat-class scratchpad |
| Clock, Calendar, Secrets, Fonts, Color | GNOME Clocks, Calendar/Merkuro, Secrets/KeePassXC + Secret Service, Font Manager + Character Map, Color Picker |

Firefox and Foot are the browser and terminal; Rot configures them, it
does not replace them.

`rot-text` owns fonts, shaping, layout, glyph cache (bounded, atlas per
scale) and rasterization. `rot-ui` owns the widget tree, layout, input,
focus, styling (from `rot-theme` tokens) and drawing. GPU rendering is an
optional later backend behind the same painter interface, added only when
a measured workload needs it.
## Compositor (`apps/rot-wm`)
A thin Smithay shell around `rot-layout`: Smithay speaks the protocols and
drives the hardware, `rot_layout::State` decides where every window goes.
The compositor never computes layout itself.
- **Smithay 0.7.0 from crates.io**, pinned `=0.7.0` (locked in
  `Cargo.lock`): a release with everything this slice needs
  (`DrmOutputManager`, ext-session-lock, cursor-shape, idle-notify), so no
  git dependency. Default features off; no XWayland, Vulkan or pixman.
- **One thread**, one calloop event loop (no async runtime): Wayland
  clients, libinput, udev, the libseat session, DRM vblanks, timers,
  signals (signalfd: SIGCHLD reaps, SIGHUP reloads, SIGTERM/SIGINT exit)
  and the IPC socket are all loop sources.
- **Data flow:** protocol event or action → `State` method → `apply()`:
  `State::arrange()` becomes `Frame`s (`wm.rs`, unit-tested without a
  display): border and client rectangles in physical pixels. `apply()`
  sends configures (size, tiled/fullscreen/activated), positions windows
  in the Smithay `Space` for hit-testing and output enter/leave, moves
  keyboard focus to `State::focused()` (unless the lock, an exclusive
  layer surface or a clicked on-demand layer surface has it), emits IPC
  events and queues a redraw. A window enters `State` at its initial
  commit, so the first configure already has its tiled size.
- **Backends:** DRM/KMS (libseat session, VT switching, udev hotplug,
  libinput, one GBM/EGL GLES renderer on the primary GPU, one
  `DrmCompositor` per connector) by default; `--nested` runs in a winit
  window with an `OutputDamageTracker`. Displays on secondary GPUs are
  not driven yet. A failing connector, commit or frame is logged and
  retried; it never ends the session.
- **Rendering:** redraw only when something changed (commit, layout,
  cursor); damage tracking (`DrmCompositor` uses Smithay's damage tracker
  plus planes and direct scan-out) renders only changed regions, and an
  empty frame is not submitted. Frame callbacks go to visible surfaces
  after each frame. Order: cursor, overlay layer, top layer (below a
  fullscreen window), windows by `z`, bottom and background layers, solid
  `background` token. Borders: `border_width` logical px snapped to whole
  physical px, a 1 px `bevel_light`/`bevel_dark` raised edge outside a
  ring of `focused` (accent) / `unfocused` / `urgent`; no radius, no
  shadow. Decorations are always server-side (chromeless).
- **Session lock** (ext-session-lock-v1): while locked only lock surfaces
  and black are rendered, bindings and IPC actions are refused (VT
  switching still works). The lock is confirmed after every output showed
  a locked frame. If the locker dies the session stays locked and blank;
  a new locker may take over. Only the current locker's own unlock is
  honoured.
- **Configuration** `wm.toml` (`rot_core::config::component_from_layers`):
  compiled-in defaults (`apps/rot-wm/data/wm.toml`, installed as
  `/usr/share/rot/wm.toml`) < `/etc/rot/wm.toml` < `~/.config/rot/wm.toml`.
  `[general]`, `[input.keyboard]`, `[input.pointer]`, `[[output]]`,
  `[[rule]]` (rot-layout `Rule`), `[bindings]` (combo → action string;
  `"none"` unbinds). Actions are one typed enum shared by bindings and
  IPC. Reload on the `reload` action or SIGHUP; an invalid file keeps the
  last good config and logs every problem with its key. Colours come from
  `rot.toml [appearance]` through `rot-theme` (built-in `rot` palette as
  fallback). The tag count is fixed per session.
- **IPC:** `$XDG_RUNTIME_DIR/rot-wm-$WAYLAND_DISPLAY.sock` (0600, peer uid
  checked with `SO_PEERCRED`), newline-delimited JSON with `"v": 1`, 64 KiB
  message limit, 1 MiB bounded outgoing queue per client (slow
  subscribers are dropped, never waited for). Requests: `version`,
  `outputs`, `windows`, `tags`, `action`, `subscribe` (`focus`, `window`,
  `tags`, `outputs`). `rot-wm msg` is the client.
- **Session:** `/usr/share/wayland-sessions/rot.desktop` (`Exec=rot-wm`).
  Children get `WAYLAND_DISPLAY`, `XDG_CURRENT_DESKTOP=rot`,
  `XDG_SESSION_TYPE=wayland`, `ROT_WM_SOCK`; on DRM the same variables are
  imported into the systemd user manager and D-Bus activation. Programs
  are resolved to an absolute path and started with an argument vector,
  never a shell, in their own session with a clean signal mask. Exception
  to the `rot_sys::process::Cmd` rule: `Cmd` has no detached spawn, so
  `rot-wm` uses `std::process::Command` directly with the same rules
  (absolute path, argv); move it to `Cmd` once `rot-sys` offers one.

## Packages

Split Arch packages from one `PKGBUILD` in `arch/pkgbuilds/rot`:
`rot-cli` (the `rot` binary; no GUI deps), `rot-data` (catalog, templates,
palettes), `rot-branding` (logos, artwork), `rot-wm` (compositor, its
example config and the `rot` Wayland session). Profiles are not
palettes), `rot-branding` (logos, artwork), `rot-install` (the installer;
on the live ISO, which also carries the Rot packages as a local repository
in `/opt/rot/repo` for pacstrap). Profiles are not
metapackages: `rot catalog resolve <profile>` produces the package list
for pacstrap/the installer, so every package stays individually removable.
Installing themes never pulls the compositor; removing Rot packages
leaves a conventional Arch system. `ci/rot-dev.py packages` builds the
release PKGBUILDs from `git archive HEAD`, unprivileged.

## Status

Levels: implemented → compiled → unit-tested → packaged → runtime-tested →
hardware-verified → release-ready. Only claim what is recorded here.

| Component | Level | Notes |
|---|---|---|
| rot-sys | compiled, smoke-run | salvaged from the NixOS-era crate; `hw` probes ran read-only on an x86_64 NVIDIA host |
| rot-core | unit-tested | catalog + validation, layered config, pacman CLI integration (`--` before names), profiles |
| independent review #1 | done | storage/CLI/rot-sys review: 1 critical (cloned-disk PARTUUIDs), 2 high, 1 medium, 5 low; CLI/rot-sys/profile fixes applied and VM-verified, storage fixes in progress |
| rot (CLI) | packaged, VM-tested | installed with pacman -U in an x86_64 Arch VM: status, doctor, hardware, group add/remove, add, config set/reset/check, theme set/apply, profile export/diff/apply (backups verified), news; argv injection refused |
| arch/catalog.toml | verified | 0 problems against Arch, ALARM, asahi-alarm, AUR (2026-12-08) |
| rot-cli/rot-data/rot-branding | packaged, VM-tested | built with makepkg, installed and upgraded in the VM |
| Rot repository + rot-keyring | not started | needs a signing key decision; the catalog references it |
| rot-update-check.timer | VM-tested | sysusers account, sandbox exposure 1.8 (systemd-analyze), writes /var/lib/rot/updates.json read by `rot status`; opt-in |
| snapshots | not started | snapper/snap-pac groups exist; Rot configuration comes with the installer |
| rot-theme | unit-tested | Rgba/WCAG, palettes (`rot`, `rot-contrast`), Base16/24 import (all 386 schemes meet contrast minimums; 11 with a non-subtle base01 get a derived surface), template renderer, all `themes/templates/*.in` render |
| rot-storage | unit-tested | planning, digests, revalidation, step generation, executor control flow and receipts tested against fixture lsblk JSON with a recording runner; independent safety review findings fixed with a regression test each (duplicate PARTUUIDs / new-id collisions refused, kernel device paths verified per step, no kernels on a reused ESP, receipt ownership on all identity fields, hibernated NTFS on any written disk, private temp mount dir, root-only execution); `discover`/inspections, the device probe (sysfs, `blkid -p`) and the generated commands have never run on real disks (runtime-unverified, not release-ready) |
| rot-layout | unit-tested | geometry + snapping (all 12 layout variants × n 1..12 × scales 1–3 fill exactly), manual trees, tag/output/focus state, rules, floating placement; not yet driven by a compositor |
| rot-wm | packaged, VM-tested (first slice) | 2026-12-09, x86_64 VM, virtio-gpu + llvmpipe: starts from a tty1 login via libseat/logind, KMS 1280x800@75, EGL/GLES, IPC (spawn/windows/tags), master-stack tiling with gaps and borders verified on screen with 3 foot windows. Found: focused border not visually distinct, session does not apply rot-defaults (XDG_CONFIG_DIRS) or `rot theme apply`, no cursor theme. Not yet: XWayland and the protocols listed under Compositor |
| rot-install | VM-tested end to end (one path) | 2026-12-09, x86_64 UEFI VM (OVMF): unattended install of profile standard onto a second virtio disk selected by serial — erase, GPT, ESP, LUKS2, btrfs with 5 subvolumes, zram, pacstrap of 124 packages, systemd initramfs, systemd-boot, services, snapper, receipt — exit 0; the installed disk then booted on a fresh UEFI machine: systemd-boot → LUKS prompt → unlocked → greetd/tuigreet → login → sway session. The installer refused its own system disk. Found and fixed: gpg-agent left by `pacstrap -K` kept /mnt busy (stop step added; verified by a second install — profile minimal, ext4, no encryption — after which `umount -R /mnt` succeeds). Untested: TUI on a real terminal, BIOS/GRUB, alongside Windows, manual, Apple Silicon first boot |

### Gaps

Every `ROT-GAP(<id>)` marker in the code has a row here, and every row has
at least one marker (checked by `ci/rot-dev.py check-gaps`).

| Id | Component | Missing |
|---|---|---|
| alt-desktop-themes | rot-theme / rot-defaults | Packaged integration of the generated themes into alternative desktops (include snippets per desktop), GTK 3/4 and Qt themes, Openbox themerc |
