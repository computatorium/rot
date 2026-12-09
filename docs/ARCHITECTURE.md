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
system. New code follows these; deviations need a recorded reason. The
detailed rules for look, layout, wording and terminal output (spacing and
type scales, window and dialog anatomy, CLI style) are `docs/DESIGN.md`.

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
  comes from `rot.toml [appearance]` via `rot-theme` tokens, loaded only by
  `rot_core::appearance`. No component defines its own colours, fonts,
  spacing or motion; sizes come from `rot_ui::Metrics` and the `TextRole`
  scale.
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
- **Panics.** Panicking calls (`unwrap`, `expect`, `panic!`, `todo!`,
  `unimplemented!`, indexing/slicing) are denied outside tests (workspace lints).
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
| `crates/rot-base` | lib | the shared vocabulary (`docs/plans/core.md` §2): logical `Bounds` and physical `PxRect` edges, the one rounding rule `px`/`snap`/`line_px`, heap-free `Damage`, the byte-bounded O(1) `Lru`, thread-local `stats` counters, `CountingAlloc` (feature `count-alloc`) | std only |
| `crates/rot-sys` | lib | process spawning (argv only, never a shell; `Cmd::detach` for programs that outlive the caller and `Cmd::spawn_lines` for a followed line stream (`Lines`, ended and reaped on drop): double fork so nothing is reaped, own session, default signal dispositions and empty mask, stdio on /dev/null), cancellation, atomic writes, locks, secrets, hardware discovery (`hw`), and every `libc` call outside rot-base and rot-wm's DRM/EGL behind a safe API (`user`, `signal` (pidfd), `ipc::peer_uid`, `inotify`, `locale`, `sysconf`, `term`, `poll`, `fsutil::{exchange, open_*, home, xdg_*}`); the workspace denies `unsafe_code` | std, libc, signal-hook |
| `crates/rot-core` | lib | config schema + migrations, package/profile catalog, portable profiles, pacman queries, system health checks + repairs, boot inspection, snapper and restic argv, the one human formatter (`fmt`), `file://` URIs and percent-encoding (`uri`), calendar dates and locale (`locale`: presentation over jiff), the one inotify watcher, batcher and `MountWatch` (`watch`), previewable command `Step`s, the one appearance loader (`appearance`: data dir, palette lookup, `[appearance]` check, `load_tokens`) | rot-sys, rot-theme, serde, serde_json, toml |
| `crates/rot-storage` | lib | storage discovery, **pure** planning, plan digests, revalidation, command generation, installation receipts, privileged executor | rot-core, rot-sys, serde, serde_json, toml, sha2, thiserror |
| `crates/rot-theme` | lib | semantic design tokens, palettes, Base16/24 import, outward theme rendering | serde, toml |
| `crates/rot-layout` | lib | pure window-management core: geometry, layouts, trees, tags/workspaces, focus, rules, floating | rot-base (pixel rounding), serde (optional) |
| `crates/rot-install` | lib | installer configuration + validation, generated system files, ordered post-storage steps (pacstrap, configuration, boot loader, services, receipt), live-system facts | rot-core, rot-storage, rot-sys, serde, toml |
| `apps/rot` | bin | `rot` CLI | rot-core, rot-sys, rot-storage, rot-theme |
| `apps/rot-wm` | bin + lib | Wayland compositor (`rot-wm`, `rot-wm msg`); the lib (`wm.toml` parsing, validation, xkb keymap check; feature `compositor` off) is what Rot Settings validates against | rot-core, rot-sys, rot-theme, rot-layout, xkbcommon; compositor: smithay (git, pinned), rot-text, rot-desktop, calloop, tracing |
| `apps/rot-install` | bin | `rot-install`: ratatui TUI, `--config` unattended, `--dry-run`, `--firstboot`, `--list-disks` | rot-install, rot-storage, rot-core, rot-sys, ratatui |
| `crates/rot-text` | lib | fonts (fontique/Fontconfig), shaping + bidi + line breaking (parley), glyph rasterization (swash), bounded glyph cache, compositing into 8-bit RGBA/BGRA | rot-base, rot-theme, parley, swash, unicode-segmentation, anyhow |
| `crates/rot-ui` | lib | native toolkit: widget tree, layout, painter (tiny-skia), theme looks, input/focus, Wayland surfaces (SCTK + calloop), clipboard, IME, AccessKit | rot-base, rot-text, rot-theme, rot-core, smithay-client-toolkit, wayland-backend (`client_system`: libwayland-client), tiny-skia, accesskit_unix (feature `accessibility`) |
| `crates/rot-desktop` | lib | the desktop services every app shares, one implementation each: Desktop Entries (`entry`), launching (`launch`: through rot-wm IPC in a session, else `Cmd::detach`; the Default-applications Terminal role `rot.toml [desktop] terminal`, default `foot`; opening files by type and links by `x-scheme-handler/*`), the freedesktop Trash (`trash`), the freedesktop thumbnail cache (`thumbs`: MD5-named PNGs with `Thumb::URI`/`Thumb::MTime`, atomic 0600 writes, `fail/rot` markers), file types and default applications (`mime`: shared-mime-info globs/subclasses/aliases, `mimeapps.list` read and written per the XDG spec, no `xdg-mime`), icon theme lookup (`icons`: `index.theme` cache, Inherits, hicolor, pixmaps, PNG before SVG; theme from `rot.toml [appearance] icon_theme`), the rot-wm IPC client (`wm`), async D-Bus with executor-less connections (`abus`: backoff, `NameOwnerChanged` waits, one log line per state change) and its UPower and NetworkManager readers (`upower`, `nm`), desktop notifications with actions (`notify`), the Secret Service client (`secrets`), the `wpctl` volume reader, coalescing re-read thread and the one async `pactl subscribe` follower (`audio`, on `Cmd::spawn_lines`), the test-only `abus::PrivateBus`. Users: launcher, Explorer, shell, Settings | rot-sys, rot-core, rot-theme, zbus (async), async-io, futures-lite, serde, serde_json, toml |
| `apps/rot-launch` | bin | `rot-launch`: application launcher (layer shell), `--dmenu` chooser | rot-ui, rot-desktop, rot-core, rot-sys |
| `apps/rot-settings` | bin | `rot-settings`: system-wide settings (sidebar categories, search, forms; live pages for displays, sound, network, power, default applications) | rot-ui, rot-desktop, rot-core, rot-sys, rot-theme, rot-wm (lib), smithay-client-toolkit (wlr-output-management on rot-ui's connection), zbus (async, `rot_desktop::abus`, one worker thread) |
| `apps/rot-monitor` | bin | `rot-monitor`: Processes (flat/tree table, signals), Resources (meters), Services (systemd over D-Bus), Logs (journal) | rot-ui, rot-desktop, rot-core |
| `apps/rot-software` | bin | `rot-software`: Groups (catalog), Search, Installed (+ orphans), Updates (+ Arch news); previews every change, runs it through pkexec + pacman | rot-ui, rot-core, rot-sys |
| `apps/rot-explorer` | bin | `rot-explorer`: file manager (details table, sidebar, breadcrumbs, live inotify updates through `rot_core::watch` (folder policy in `watch.rs`), copy/move/Trash engine on a worker over `rot_desktop::trash`, Properties) | rot-ui, rot-desktop, rot-core, rot-sys |
| `apps/rot-clock` | bin | `rot-clock`: World (zone list from tzdata, minute-aligned ticks), Alarms (user-owned systemd timers `rot-alarm-<id>`), Timers (transient `systemd-run` units), Stopwatch (in-app); `rot-clock --ring alarm\|timer <id>` is what the units run (notification with Stop/Snooze, `pw-play` loop, no window) | rot-ui, rot-desktop, rot-core, rot-sys, jiff, getrandom |
| `apps/rot-shell` | bin | `rot-shell`: per-output bar and notification daemon in one process; `rot-shell msg` controls it | rot-ui (multi-surface `run_multi`; the bar, notification cards, tray and calendar are rot-ui widgets on the shared `Env`), rot-desktop, rot-text, rot-core, rot-sys, smithay-client-toolkit (ext-workspace / foreign-toplevel on rot-ui's connection), zbus (async, one system and one session connection on one worker thread) |
| `arch/` | data | catalog, PKGBUILDs, profiles, archiso, pacman config | — |
| `themes/` | data | outward theme templates (`*.in`), Base16/24 scheme collection | — |
| `assets/` | data | branding, artwork | — |

Hard rules:

- Headless crates (`rot-sys`, `rot-core`, `rot-storage`, `rot-theme`,
  `rot-layout`, `rot-base`) never depend on graphics, Wayland, Smithay or a TUI library.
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
`mono_font`, `size`; the type scale `TextRole` with `Typography::size/weight`,
two weights 400/600) + density (`Spacing`, a 4 px grid at normal; `radius`
is 0) and motion parameters. Selection defaults to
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
| Editor text buffer | `ropey` (LF/CRLF/CR lines only) | O(log n) edits and byte↔line mapping, O(1) copy-on-write snapshots for workers |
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

### As built (first slice)

**rot-base.** The core-plan C1 package (`docs/plans/core.md`). One home for the
units (`Bounds`, `PxRect`, `px` computed in f64 and rounded half away from
zero, `snap`, `line_px`), `Damage` (`Copy`, `[PxRect; 8]` + length, `take_into`
merges into another `Damage`; overflow collapses to the bounding box), `Lru<K, V>`
(slab with `u32` links + `HashMap`; `get`/`peek`/`insert`/`remove` O(1), `get`
makes no allocation, a value costing more than the budget is refused),
`stats` (a closed `Stat` set of thread-local counters, `snapshot`/`since`/`reset`)
and `CountingAlloc`. rot-ui's `geom` re-exports them, rot-layout rounds through
`rot_base::px`, and the rot-text `GlyphCache` is a thin wrapper over `Lru`
(the sort-all eviction is gone). Tests: Lru 100k random operations against a
model, counted zero-allocation `get`/`peek`/`Damage`, and a 10k-edge snapping
parity test between rot-ui and rot-layout at seven scales.

**rot-ui Env (core-plan C3).** One `Env` per thread (`Env::current()`, held weakly by a
thread-local, strongly by every `Ui`) owns the `TextSystem`, the resolved `Theme`, an
epoch counter, the app-style hook and the `ImageStore`. Popups, dialogs and shell bars
are `Ui::new_like()` trees over the same `Env`, so a process has one font collection and
one glyph cache (`stats::TextSystems`), and the `text_pool`/lending code is gone.
`set_tokens`/`set_app_style` write the `Env` and bump the epoch; every other `Ui`
invalidates and repaints at its next layout. `Theme` precomputes one `TextStyle` per
`TextRole`; `text_style(&Look)` borrows, and `Look.face` is an `Arc`, so cloning a `Look`
never allocates. `ImageStore` (16 MiB decoded, 8 MiB scaled, both `Lru`) interns icon names,
answers `PaintCx::icon(name, px)` at once and loads misses on the `rot-ui-images` thread
(resolver and decode off the UI thread); a result wakes the loop through a calloop channel
installed by the platform layer and damages the widgets that painted a fallback.
`PaintCx::scaled` resamples once per image and size; `Painter::image` only blits exact
sizes (`image_nearest` for the rest). Each `Win` records its output and picks
LCD anti-aliasing only for an unrotated scale-1 horizontal-RGB/BGR output
(`text-subpixel-config` is closed). Tests: shared text system, off-thread resolution, one
scale per size, cross-`Ui` restyle, zero-allocation `Look` clone, render-config policy.

**One clock, one watcher.** The core-plan C5 package. jiff 0.2 is the only
calendar, zone and DST implementation (system tz database, `TZ`);
`rot_core::locale::CivilDate` is a newtype over `jiff::civil::Date`
(`year()/month()/day()` accessors, `From` both ways, `Weekday` converts to
`jiff::civil::Weekday`), `local_to_unix`/`at_unix` take a `&TimeZone`, and
`locale::strftime(&Zoned, pattern)` expands the glibc conversions with the
locale's names (checked against `strftime_l` in tests). `fmt` formats through
jiff; `localtime_r` and the civil-day arithmetic are gone from rot-core.
`rot_core::watch` is the one inotify implementation (`Watcher`: `add`,
`drain` to `Event`s plus an overflow flag; `Batcher`); rot-ui keeps only the
appearance policy and Explorer only its folder policy. rot-shell's libc
`strftime` remains until C10.

**rot-text.** `TextSystem` owns the parley `FontContext` (fontique with
the system Fontconfig backend, linked, not dlopened) and `LayoutContext`,
a swash `ScaleContext` and the glyph cache. `TextStyle::ui/mono(&Typography)`
take family and size from theme tokens (callers never name fonts; a generic
family and emoji follow every list for fallback); ligatures (`liga`, `clig`,
`dlig`) off unless `appearance.ligatures`, `tnum` per style.
`layout(text, style, max_width, scale)` / `layout_rich(…, spans)` shape at
the display scale, so all internal coordinates are physical pixels and every
accessor returns logical pixels: lines (top, height, baseline, width, byte
range), ascent/descent, `hit(x, y)`, `caret(i)`, `selection_rects(range)`
(several per line in mixed-direction text), `move_caret(i, Motion)` for
visual moves; `prev/next_grapheme` and `prev/next_word` are the logical
steps. `draw(layout, canvas, origin_px, colour)` rasterizes with swash —
hinted up to 24 physical px, grayscale by default, horizontal RGB/BGR
subpixel only through `RenderConfig` per output; baselines snap to whole
pixels, x is quantized to ¼ px — and composites straight into the
premultiplied target (RGBA, or BGRA for `wl_shm`), clipped. Colour glyphs
(COLR, CBDT) blend as images. Cache: one mask per (font blob, index, glyph,
size in 1/64 px, x bucket, mode, hinting, variation/synthesis hash), LRU by
bytes (4 MiB default) on `rot_base::Lru`, which evicts the least recently used entry one at a time in O(1). No atlas: on the
CPU a per-glyph mask blits as fast as an atlas slot and needs no packing.

**rot-ui.** Layers, each usable alone and testable without Wayland:
`geom` (re-exports `rot-base`: logical `Bounds` stored as edges; `snap` rounds edges, never sizes;
`line_px` gives whole-pixel lines ≥ 1; `Damage` is a fixed `[PxRect; 8]` with no heap, `Ui::take_damage` returns it by value;
`rot_layout::snap` rounds through the same `rot_base::px`, tested edge for edge), `layout`
(one-pass measure/arrange: flex row/column with gap, padding, align,
justify, grow/shrink, fixed/min/max; equal-column grid; vertical scroll
area; rows mirror for RTL; `Space` steps follow the density token),
`TextEdit` (text + caret + selection model shared by text widgets),
`theme` (`Tokens` → `Metrics` + one `Look` per widget family; `LookOverride`
per instance, `Ui::set_app_style` per app; `load_tokens()` reads
`rot.toml [appearance]` exactly like the `rot` CLI), `Painter` (exact
rectangles, frames, 1 px precision bevels, text, tiny-skia paths via a
scratch pixmap; GPU later behind the same methods), `Widget` + `Ui`
(retained tree of `Box<dyn Widget>` with typed `Id<W>`; a widget = state +
`measure` + `input` + `paint` from its `Look` + `access`; the tree owns
layout, focus chain, pointer capture, multi-click, scroll bubbling, damage
per widget and app-facing `Event`s / platform `Request`s), and the
platform layer `run(WindowSpec, Ui, App)`: one calloop loop (after each
dispatch, app events and requests settle for at most 8 rounds; the rest
continues from a calloop idle callback, never waiting for the next wakeup),
xdg-toplevel (server-side decorations requested) or layer surface (size
from output fractions or content), wl_shm buffers from a `SlotPool` per
surface (sized for two of its buffers, so popups and tooltips get small
ones; recreated smaller once its need drops below a quarter and no buffer
is on screen) where each buffer remembers the damage it has not seen (only
that region is repainted),
`damage_buffer` + frame callbacks, nothing drawn without damage,
fractional-scale-v1 + viewporter (integer buffer scale otherwise),
keyboard via xkbcommon with compositor repeat, value120 wheel,
cursor-shape-v1, clipboard + primary selection (any MIME types: offers produced lazily on a worker thread, reads picked by the reader's preference and read without blocking; `ClipData`, `Request::PasteAs`), text-input-v3
preedit/commit, AccessKit over AT-SPI (feature `accessibility`, default on).
Widgets of this slice: `Label`, `Button`, `Checkbox`, `TextInput` (visual
bidi caret moves, Ctrl+Left/Right words, Home/End, selection by
Shift/drag/double/triple click, inverted selection, clipboard, middle-click
primary paste, IME preedit), `List` (virtualized: only visible rows are
shaped, painted and exported; keyboard, wheel, click), `Table` / `Tree` (see below), `Separator`,
`Container` (+ `Layout::scroll()` areas), and the second slice:
`RadioGroup`, `Switch`, `Slider`, `SpinBox`, `ComboBox` (popup list, search
field above 8 entries), `ScrollBar` (scroll areas and lists have thin
classic scrollbars with track, thumb, click-to-page and drag; the overlay
variant is `LookOverride::overlay`), `MenuBar`/`MenuPanel`/`ContextMenu`
(items with accelerators from the shortcut registry, check/radio items,
submenus, `&` mnemonics, F10/Alt+letter, arrows, Enter, Esc closes one level,
type-to-select), tooltips (`Ui::set_tooltip`, delay = 6 × the motion token),
dialogs (`Ui::open_dialog`, `MessageDialog`). **Table and tree** (`widgets/table.rs`, `tree.rs`):
`Table<M: TableModel>` is virtualized over an app-owned model (row count, a stable `u64` key per
row, `cell(row, col) -> Cell` with optional colour/muted/bold, `row_of_key`); only rows in the
viewport are shaped (layouts cached while visible, elided with an ellipsis at a grapheme),
painted and exported, vertical offsets are `f64`, row edges are one `f32` shared by neighbours
(gap-free at fractional scales). Columns (`Column`: title, alignment, default/min/max width,
resizable, sortable, numeric = right aligned + tabular numerals, visibility) scroll horizontally
with a fixed header; headers draw a raised bevel and a triangle for the sorted column; a click
toggles asc/desc and emits `Event::SortRequested(table, column, dir)` (the app supplies sorted
data and calls `Table::update`); dragging a header edge resizes (`resize_width`, absolute from the
drag start, `ColumnsChanged` on release, `CursorShape::ResizeCol`); thin scrollbars as in `List`.
Selection is a set of keys (`Selection`): click, Ctrl+click, Shift+click (range from the anchor),
Ctrl+Shift+click, arrows/PageUp/PageDown/Home/End with Shift extending, Ctrl+arrows moving the
cursor only, Ctrl+Space, Ctrl+A (multi tables), type-ahead on the sort column (first visible
column otherwise); `Table::update`/`refresh` keep the selected keys that still exist and the
cursor on its key (or row index). Enter/double click `Activated(table, row)`, right click/Menu
key/Shift+F10 `RowContext { table, key, x, y }` (`key: None` on empty space), header right click
`HeaderContext`. Row-level damage: hover, selection and cursor changes call `Cx::repaint_rect`
for the rows involved only (press/release do not repaint the whole widget: `press_feedback`),
and the app updates rows in place with `Ui::get_mut_quiet` + `Table::rows_changed` +
`Ui::damage_bounds`. `Look::stripe` (off) shades every second row, `Table::header_look` overrides
header appearance. `Tree<C> = Table<TreeData<C>>`: `TreeData` flattens the expanded nodes (depth,
disclosure triangle, indent in the first column), Left/Right collapse/expand/move to parent/first
child, lazy children (`Event::TreeExpandRequested(tree, key)` then `TreeData::set_children`), a
collapse that hides the selection moves it to the collapsed node. Modifier keys reach pointer
gestures through `Ui::set_modifiers` / `Cx::mods`. AccessKit: table with row/column counts, a
header row of column headers (sort direction) and the visible rows/cells with real row and column
indices, selected and (tree) level/expanded. Tests: exact pixels at scales 1 and 1.5 (header,
sort indicator, selected-row inversion, elided cell, numeric alignment), resize/sort/selection/
window maths, 5 million row table, row-level damage, tree flattening and keyboard. Each Wayland surface is a
`Win` (own `Ui`, scale, buffers) of the one loop: the main window or layer
surface, `xdg_popup`s (positioner with anchor/gravity/flip/slide; grab for
menus and combos so the compositor dismisses on an outside click; a request
from a surface opens a child of that surface, results return to the owning
widget as `Input::Popup`), and dialogs (`xdg_toplevel` with parent, the
`xdg-dialog-v1` modal hint where offered; the parent gets no input while a
modal dialog is open; a dialog opens at the spec width (or the content's
narrowest width, if wider) and the content's height there, which is its
minimum height, with the narrowest width that still fits it as minimum
width; it is user-resizable and its body reflows on every configure). A popup's content is a small app of its own
(`PopupContent`). Popups follow their parent: positioners are reactive
(xdg_wm_base v3+), and when the owner widget moves, the parent resizes or
the content's preferred size changes, the loop sends `xdg_popup.reposition`
with the new anchor and size (anchor/size maths pure in
`wayland/popups.rs`, unit-tested); the configure's final rectangle is kept
and handed to `PopupContent::placed` with the popup's `Ui` resized (before
v3 only the size follows). Each `Ui` has a shortcut registry (`Ui::bind_shortcut`;
global chords run before the focused widget, focused ones after; conflicts are
refused with an error to report); chords and menu items both emit
`Event::Command`. `App::start` hands the app a `Waker` (Clone + Send, a calloop channel):
worker threads call `send(msg)` and the loop calls `App::message` on the UI
thread, then repaints; `send_after(delay, msg)` delivers through a calloop
timer (debounce, timeouts). `run(WindowSpec, Ui, App)` is a thin convenience over
`run_multi(title, app_id, tokens, impl MultiApp)`: the app opens and closes any
number of top-level surfaces at runtime through `Host` (`open(WindowSpec,
Option<OutputId>, Ui) -> SurfaceId`, `close`, `ui`, `set_layer`, `outputs`),
each with its own `Ui`; callbacks carry the `SurfaceId`; `output` events
(`OutputEvent::{Added, Changed, Removed}` with name and scale) let it keep one
bar per output; popups, tooltips and dialogs work on every surface (layer
surfaces included) and their events reach the opening surface. `TextInput::password()` is a masked field (one bullet per grapheme; no copy, cut, primary selection or IME; role PasswordInput with no value; old text overwritten). `Ui::close_dialog(id)` / `Host::close_dialog(surface, id)` let the app end a dialog it opened, without a result. `Host::wire()` / `App::wire` give a `Wire` (GlobalList, QueueHandle, `set_extra`) to bind further protocols on rot-ui's connection: the object user data implements sctk `Dispatch2<_, WlState>` and reaches the app's `Rc` state with `WlState::extra`; results go to the app as `Message`s (rot-shell: ext-workspace and foreign-toplevel; rot-settings: wlr-output-management). The surface
and output bookkeeping is pure (`surfaces.rs`, unit-tested). `watch` follows `rot.toml` and the palette directories with
inotify on the loop: a valid change calls `Ui::set_tokens` everywhere, an
invalid one keeps the last good theme and logs one line. Feedback, command and navigation widgets (`progress.rs`, `meter.rs`,
`chart.rs`, `status.rs`, `search.rs`, `toolbar.rs`, `breadcrumbs.rs`):
`Progress` (determinate `set_value`, indeterminate sweep advanced by the
driver with `tick(dt)`/`set_phase` — no timers in widgets — static stripes
with `appearance.motion = false`, optional label inverted over the bar),
`LevelMeter` (0..1 with warning/urgent `Tone` levels, optional label and
value text, sub-0.2 % noise ignored), `Sparkline` and `LineChart` (fixed
ring buffers, newest at the right, fixed or auto range, 1 px lines through
pixel centres, horizontal grid lines, optional range labels), `StatusBar`
(toned transient message, `clear_message_if`, keyed permanent fields,
progress slot with Cancel = `Event::Clicked(status_bar)`), `SearchField`
(a `TextInput` with a × button; Esc clears, then passes; Up/Down reach the
app as `Event::Key`), `Toolbar` (app-supplied `ToolItem`s: command, label,
icon name, tooltip, toggle, enabled, separators; `Event::Command`; items
that do not fit go into a "»" `MenuPanel`; per-item tooltips through
`Widget::tooltip`; icons draw once an icon resolver exists, the label is
the fallback), `Breadcrumbs` (flat segment buttons, leading segments elided
into a "…" menu, `Event::SelectionChanged(id, index)`). Looks: `Theme::meter`,
`toolbar`, `status`. Dates and colours (`date_grid.rs`, `date_edit.rs`, `color_picker.rs`, checkpoint D):
`DateGrid` (month grid in compact mode or full mode with per-day `DayItem` chips,
a "+N more" line, ISO week numbers, header arrows; first weekday from
`rot_core::locale`; arrows/PageUp/PageDown/Home/End move the selection, Ctrl
by year; `Event::SelectionChanged/Activated/RowActivated(key)/RowContext`;
cells exported to assistive technology), `DateEdit` (segmented or typed text
in the locale's order, Up/Down step, Enter applies, a month pop-up),
`TimeEdit` (H/M/(S)/AM-PM segments, 12 or 24 h from the locale, typed digits
advance), `ColorPicker` (saturation/value square, hue and alpha strips drawn
as cached images at physical size, hex/CSS field, R G B (A) `SpinBox`es; the
model keeps the hue through greys; Tab walks the parts) and `ColorButton`
(swatch that opens a picker; applies when the pop-up closes, Esc cancels;
translucent colours over a checkerboard from `sunken`/`raised`). Composite
widgets embed `TextInput`/`SpinBox` through `Cx::part`/`PaintCx::part`.
`rot_core::locale` (S2): `CivilDate`, `Weekday`, month/weekday names, first
weekday, 12/24 h and date order from the glibc `LC_TIME` of `LC_ALL/LC_TIME/LANG`
through `newlocale`/`nl_langinfo_l` (no process-global `setlocale`), `strftime`,
`local_to_unix` with an explicit jiff `TimeZone` (DST gaps and overlaps, jiff's `compatible`),
date math with month clamping (unit-tested: recurrence by month/year/week,
time zones, DST days of 23 and 25 h). `rot_theme::Rgba` gains HSV, HSL,
Oklab/Oklch, CIE Lab (D65), CSS Color parse/format and the 148 CSS names
(`space.rs`, S8). `rot_desktop::notify` (S3): `Notification` builder with
actions, urgency, resident/timeout, `show/close/wait_action/show_and_wait`
over zbus, plus the old `send`/`problem`. `rot_desktop::secrets` (S6):
Secret Service client on the `secret-service` crate 5.2 (zbus 5, the
workspace's single zbus; used on the `abus` connection) with direct zbus for
Lock/Unlock prompts, `SetAlias` (default collection) and collection/item
changes (`change_rules/change_events`); secrets are `rot_sys::Secret`.
The remaining
component families are gaps below, each marked where it plugs in
(`widgets/mod.rs`, `dialog.rs`). The platform layer is the module tree
`wayland/` (`mod.rs` loop and `State`, `app.rs`, `spec.rs`, `win.rs`,
`surface.rs`, `popups.rs`, `dialogs.rs`, `seat.rs`, `data.rs`, `ime.rs`,
`protocols.rs`, `video.rs`).

**VideoSurface and fonts** (checkpoint E; `rot-ui/src/video.rs`, `wayland/video.rs`,
`rot-text/src/fonts.rs`). rot-ui links the system libwayland-client
(`wayland-backend` with `client_system`; every rot-ui package depends on `wayland`), so
libmpv and EGL share the process's `wl_display`. `VideoSurface` paints a transparent
hole (`Painter::clear`); after each layout `Ui` compares the box (edges rounded to whole
logical px) and the scale of every widget that answers `Widget::native_surface` with where
it was last placed and queues `SurfaceRequest::PlaceVideo`/`RemoveVideo` (removal of the
widget or its window). The platform layer owns one desynchronized `wl_subsurface` per
widget, placed below the window surface, with an empty input region (pointer and keyboard
stay with the window; overlays draw above in the window's own buffer): position by the
parent's commit, size by `wp_viewport` destination (fractional scale) or
`set_buffer_scale`; it then sends `Event::SurfaceReady(id, NativeSurface { display,
surface })` once and `Event::SurfaceResized(id, physical px, scale)` on every change.
rot-ui never attaches buffers to it and does nothing per video frame: the application
renders (libmpv render API on an EGL window surface, `video.rs` of Rot Media) on its own
thread, paced by Mesa's frame callbacks on a private queue, and must destroy its EGL
surface before removing the widget (contract in the module docs). A compositor without
`wl_subcompositor` logs one line and the app gets no `SurfaceReady`. Fonts: `TextSystem::families()`
(`Family { name, faces: Vec<Face { style, weight, italic, path, index }> }`, sorted),
`add_font_file(path)` (preview a file without installing it; refuses non-fonts),
`reload_fonts()` (after `fc-cache`; added files stay); `TextStyle::family/weight(u16)/
italic/features` (`with_weight` is gone: one way); `LookOverride::font(TextStyle)` gives one
widget instance a whole face (`Look::face`; its size unless `size` is set). Tests: placement
rounding and the place/replace/remove request sequence, face override, style names and
feature override, refusal of non-font files, family ordering and reload stability.
Compiled only (no compositor here): the subsurface wiring and the EGL hand-off.

**TextArea** (`rot-ui/src/textarea/`, checkpoint C; `Theme::editor`, `Theme::syntax`).
A multi-line editor over a `ropey` rope addressed by byte offsets (`buffer.rs`:
line/char-column ↔ offset mapping, grapheme/word steps that cross lines, CRLF one
step). Text, the undo `History`, the `Highlighter` and a bounded log of recent
edits live in one shared `Doc` (`doc.rs`); `share_buffer()` makes another view of it
and every view catches up from the log (caret/anchor, cached lines, scroll, highlight
checks), so split views need no signalling. `History` (edit.rs) is the one undo
implementation of `TextEdit` and `TextArea`: typing/erase/other grouping, explicit
`group` (Replace All = one step), bounded steps/bytes, and a saved marker
(`is_modified`/`mark_saved`, exact through undo/redo). Only the lines on screen are
shaped (parley via rot-text, tabs expanded to spaces with an offset map; rows are a
whole number of physical pixels); shaped lines live in a cache that an edit adjusts
instead of clearing (lines above stay, the edited lines are reshaped, lines below move to
their new index), a repaint reshapes nothing, and a changed highlight reshapes only
visible lines whose spans differ (`edited(first_line)` / `spans(rope, line)`; syntax
colours come from `Theme::syntax(SynRole)` = ANSI palette tokens, muted, urgent;
selected text is redrawn colourless for inversion). Scroll is `(first line, px into it)`,
so a 300 000-line file costs the same as a short one; thumb/jumps set it directly.
Optional soft wrap, line-number gutter, current-line band, margin rule, whitespace marks,
`Mark` ranges (match, current match, bracket, error underline), right-aligned annotations,
zoom, scrollbars as `List`, IME (preedit shaped inline and underlined; surrounding text =
the caret's line), clipboard and primary selection (≤ 4 MiB), double/triple click, drag
with edge scrolling, auto-indent, auto-close (complete, step over, wrap selection,
erase pair), Tab/Shift+Tab indent of lines, soft-tab backspace, AccessKit
`MultilineTextInput` whose value is the lines on screen. Deviations from the plan text:
`rope()` returns a cheap `Rope` snapshot (not `&Rope`, the buffer being shared);
caret motion is logical (not visual in bidi text); `line_col()` is 0-based with char
columns; `zoom(steps)` sets an absolute level. Tests: buffer maths, undo grouping and
saved state, the edit log, tab maps, no reshaping of unchanged lines (counter), highlight
recheck, a 300 000-line file, wrap, shared views, IME, AccessKit, exact pixels at 1× and 1.5×.

**Checkpoint A of `docs/plans/rot-ui-gaps.md`.** `Ui::set_title`,
`set_fullscreen` and `inhibit_idle` are surface requests handled for main
windows only (xdg-toplevel title and fullscreen; `zwp_idle_inhibit_manager_v1`
bound once, one log line and no effect when not offered, the inhibitor ends
with its window); the compositor's state returns once per change as
`Event::WindowState { fullscreen, maximized }`. `Layout::overlay()` gives
every child the inner bounds, placed at its measured size by its own
`Layout::anchor(x, y)` (`Stretch` fills the axis, `Start`/`End` mirror in
RTL); later children paint above and are hit first. `SplitPane` (two
children, `Metrics::sm` grab zone with a 1 px separator, drag within the
minimums, `Event::Changed` when a drag ends, `set_collapsed`, F6 / Shift+F6
between panes, `ResizeCol`/`ResizeRow` cursors) places its children through
the new widget hooks `place`, `content_size` and `child_shown`; widgets see
`Cx::rtl`. `Tabs` can be closable (× button or middle click:
`Event::TabCloseRequested`; the app removes title and page), grow and shrink
at runtime (`insert`, `remove`, `Ui::insert` for the page), carry tooltips
and overflow into scroll arrows plus a "»" menu of all titles; the strip
layout is a pure function (`strip_layout`). Drop targets: `Ui::accept_drops(id,
mimes)`; the data of the first accepted type is read off the loop like a
paste and arrives as `Event::Dropped(id, ClipData)`; `uri_list_paths` (from
`rot_core::uri`) turns `text/uri-list` into local paths. `Slider::marks`
draws ticks and the slider emits `Event::Submitted` when a drag, key or
wheel adjustment ends. Shared services moved out of Explorer:
`rot_core::watch` (the one inotify `Watcher` and `Batcher`; Explorer's folder policy to a depth lives in its `watch.rs`),
`rot_desktop::trash` (layout, `.trashinfo`, `entries`, `trash_path`),
`rot_desktop::launch::open_uri` (`file:` as paths, other schemes through
`x-scheme-handler/<scheme>` or `xdg-open`) and `rot_core::uri` (the one
percent-encoding and `file://` implementation). Tests: overlay/split/strip
maths, split divider pixels at scales 1 and 1.5, tab close, overflow and
menu, slider ticks, drop-target choice, watch batching on a real directory,
trash round trips.

**Checkpoint B of `docs/plans/rot-ui-gaps.md`.** `Canvas<D: CanvasDelegate>`
is the one scrolling custom-drawn surface: the delegate gives the content
size for a viewport (asked again only when the viewport, scale or content
changed), paints the visible part with `cx.bounds` narrowed to the viewport
(without the thin scrollbars) and sees input in content coordinates; the
canvas scrolls by wheel, arrows, Page, Home/End and the bars, hands
Ctrl+wheel to the delegate, keeps a content point steady across a size change
(`CanvasDelegate::anchor`: zoom at the pointer, drag to pan) and offers
`scroll_into_view` and `damage_content` for partial repaints. `ImageView` is
a `Canvas` delegate: `Fit::{Window, Width, Actual, Zoom}`, Ctrl+wheel zoom
at the pointer, drag to pan, a theme-coloured checkerboard behind
transparency, a crop selection (`set_crop`, `crop`: drag, move, resize,
fixed ratios), `Changed` on zoom or crop changes and `Activated(id, 0)` on
double click; shrunk images are drawn from a lazily built, per-image
box-filtered mip chain so bilinear scaling never spans more than 2x, and
`Painter::image` now renders only the visible part of a scaled image.
`TableModel::thumbnail(row)` makes `Table` (first column, row height) and
`IconGrid` (in place of the icon) draw a decoded `Image`. `FindBar` is one
focusable widget with two embedded fields and Alt+C/W/R/S option toggles;
it emits `Changed` for the query and options and `Command`s
`find_next`, `find_previous`, `replace`, `replace_all` and `find_close`;
`Matcher` (the `regex` crate; literal queries escaped, whole word, case,
multi-line anchors, `$1` expansion for regex replacements) does the
matching for the app. `FileDialog` (`open`, `save`, `folder`; `Ui::open_file_dialog`;
`DialogResult::paths`) is a dialog with a `DialogLogic` (the new hook for dialogs
whose body is more than a form: it builds the body, sees every event first and
vetoes or completes the primary button) over `SplitPane`, `List`
places, `Breadcrumbs` or the Ctrl+L path field with Tab completion, `Table`
and the filter `ComboBox`; overwriting asks in place (the primary button
becomes "Replace"). `rot_desktop::thumbs` follows the freedesktop thumbnail
specification.

## Compositor (`apps/rot-wm`)
A thin Smithay shell around `rot-layout`: Smithay speaks the protocols and
drives the hardware, `rot_layout::State` decides where every window goes —
Wayland and X11 windows alike. The compositor never computes layout itself.
- **Smithay from git, pinned** to rev `2bfaac35` (2026-12-08, the 0.7.0
  release plus ~550 commits; locked in `Cargo.lock`), features:
  DRM/GBM/EGL/libinput/libseat/udev/winit, `desktop`, `renderer_gl`,
  `renderer_multi`, `wayland_frontend`, `xwayland`. Why not 0.7.0: it
  cannot pass extra arguments to XWayland (on-demand start needs
  `-listenfd` for Rot's own sockets), has no ext-image-copy-capture /
  ext-image-capture-source, and lacks fixes Rot relies on (session-lock
  per-locker unlock, virtual keyboards as real input devices so bindings
  and idle work, xdg-decoration destruction, `last_acked` configure
  state). Move to the next crates.io release once it contains these.
  Still missing upstream (gap): async page flips for tearing.
- **One thread**, one calloop event loop (no async runtime): Wayland
  clients, XWayland's X11 connection, libinput, udev, the libseat session,
  DRM vblanks, timers, signals (signalfd: SIGCHLD reaps, SIGHUP reloads,
  SIGTERM/SIGINT exit) and the IPC socket are all loop sources.
- **Data flow:** protocol event or action → `State` method → `apply()`:
  `State::arrange()` becomes `Frame`s (`wm.rs`, unit-tested without a
  display): border and client rectangles in physical pixels. `apply()`
  sends configures (xdg: size, tiled/fullscreen/activated; X11: root
  rectangle, `_NET_WM_STATE` fullscreen/focused, only when changed),
  positions windows in the Smithay `Space` for hit-testing and output
  enter/leave, moves keyboard focus to `State::focused()` (unless the
  lock, an exclusive layer surface or a clicked on-demand layer surface
  has it), emits IPC, taskbar (foreign-toplevel) and workspace events —
  differences only, never per frame — and queues a redraw. A window
  enters `State` at its initial commit (xdg) or map request (X11), so
  the first configure already has its tiled size.
- **XWayland** (`xwayland.rs`): on demand. At session start Rot binds an
  X11 display itself (lock file, filesystem and abstract socket) and
  exports `DISPLAY` at once; the first X11 connection spawns XWayland
  with those sockets (`-listenfd`; the waiting client is accepted by it).
  If it exits the sockets are watched again and the next client starts
  a new server; three failed starts in a row (or `[xwayland] enable =
  false` after a reload) make Rot refuse X11 connections instead of
  leaving clients hanging. Smithay's `X11Wm` is the X11 window manager. Window types
  map to rot-layout kinds (`x11_kind`, unit-tested): DIALOG and modal or
  fixed-size windows → dialog, UTILITY/TOOLBAR/SPLASH → utility (both
  float centred, transients over their parent), managed MENU/TOOLTIP/
  NOTIFICATION → popup (floats where it asked, never takes focus),
  everything else tiles. Override-redirect windows (menus, tooltips) are
  not managed: drawn and hit-tested where they put themselves, above all
  windows. `_NET_WM_STATE` fullscreen requests, configure requests
  (honoured for floating windows, answered with the layout otherwise),
  `_NET_WM_MOVERESIZE`, `WM_DELETE_WINDOW`, titles, and clipboard +
  primary selection both ways are handled; keyboard focus uses
  `SetInputFocus`/`WM_TAKE_FOCUS` through a focus target that carries the
  X11 window. Games: pointer constraints, relative pointer and
  xwayland-keyboard-grab apply to X11 windows through their wl_surface.
  X11 client scale is `xwayland.scale` (default 1).
- **Backends:** DRM/KMS (libseat session, VT switching, udev hotplug,
  libinput, every DRM device of the seat; one `DrmOutput` per connector)
  by default; `--nested` runs in a winit window with an
  `OutputDamageTracker`. Multi-GPU: Smithay's `GpuManager` holds a GLES
  renderer per GPU; the primary GPU renders every output — its own
  directly, those of other GPUs (dGPU ports on hybrid laptops) through
  the multi-GPU renderer, which copies the frame to the scan-out GPU;
  display-only devices (DisplayLink) borrow the primary's allocator.
  Software rasterizers count only for the primary GPU (VMs). Outputs
  carry make/model/serial from the EDID (`edid.rs`). A failing
  connector, commit or frame is logged and retried; it never ends the
  session; three failures in a row reset the device state (another DRM
  master changed the routing). `[[output]] enable = false` (or an
  output-management client) switches a display off: the CRTC is
  released, its windows move to the other outputs, and the connector
  stays a disabled head until it is enabled again.
- **Rendering and latency:** redraw only when something changed (commit,
  layout, cursor); damage tracking renders only changed regions; an empty
  frame is not submitted. Render elements go into one `Vec` reused every
  frame. Frame callbacks and FIFO barriers go to surfaces whose primary
  scan-out output is this one, at vblank; after each render Rot records
  each surface's primary output (presentation feedback, frame-callback
  throttling of occluded surfaces to 1 Hz; windows on hidden tags get none, `wp_fractional_scale`
  updates when a window moves between outputs). `general.render_delay_ms`
  (default 0 = render right after vblank) starts the next frame that long
  before the following vblank instead, so client commits answering the
  callbacks make it in. The cursor is a `Kind::Cursor` element and goes
  to the hardware cursor plane when the driver has one.
- **Gaming path:** linux-dmabuf v4 with per-output feedback: a render
  tranche and a scan-out tranche (formats the CRTC's primary/overlay
  planes take that the renderer can also sample), so fullscreen clients
  allocating from it are scanned out directly by `DrmCompositor` (no
  composition copy). `linux-drm-syncobj-v1` explicit sync is offered when
  the GPU supports syncobj eventfds; commits wait (blocker, not a GPU
  stall) for their acquire point or, for implicit sync, their dmabuf
  fence. `[[output]] vrr = "off"|"on"|"fullscreen"` drives adaptive sync
  when the connector supports it without a modeset. `wp-tearing-control`
  hints are recorded and the policy (`general.allow_tearing`, fullscreen
  only) is implemented, but frames stay vsynced (gap `wm-tearing-async`).
  `wp-content-type`, `fifo-v1` and `presentation-time` are offered.
- **Look:** borders are `border_width` logical px snapped to whole
  physical px in the state colour — `focused` (the accent), `unfocused`,
  `urgent` — across the full width up to 2 px; from 3 px a 1 px
  `bevel_light`/`bevel_dark` raised edge sits outside the ring. No
  radius, no shadow, server-side decorations only. Tree layouts' tab and
  stack headers are compact bars (accent for the focused tab, `unfocused`
  for the other active tab, `raised` + bevel for inactive ones) carrying
  the window title (`titles.rs`: rot-text in the UI face, shrunk to fit
  the header, elided at a grapheme; one memory buffer per header,
  re-drawn only when title, size, state, scale or theme change; the text
  system is created with the first header, so sessions without tabs
  never load fonts). Title ink is `text`, or on the accent whichever of
  `text`/`background` contrasts more. Colours re-resolve from
  `rot.toml [appearance]` on reload and after `rot theme apply`.
- **Session lock** (ext-session-lock-v1): while locked only lock surfaces
  and black are rendered, bindings and IPC actions are refused (VT
  switching still works). The lock is confirmed after every output showed
  a locked frame (outputs powered off by DPMS count as locked). If the
  locker dies the session stays locked and blank; a new locker may take
  over. Only the current locker's own unlock is honoured.
- **Power and idle:** `[idle]` (replaces swayidle): after `lock_after`
  seconds without input on the seat (idle inhibitors hold it off) the
  compositor spawns `lock_command` once (never while a session lock is
  held or pending); after `dpms_after` it blanks every CRTC; any input
  wakes them. One self-re-arming calloop timer, input only stores a
  timestamp. With `lock_before_sleep` a logind `sleep` delay inhibitor is
  held (worker thread `rot-logind`, rot-desktop `abus`, one system-bus
  connection, no executor threads); on `PrepareForSleep(true)` the locker
  is spawned and the inhibitor released when ext-session-lock confirms or
  after 2 s, and taken again after resume. logind `Lock` (`loginctl
  lock-session`) spawns the locker too. `dpms on|off|toggle` is also an
  action. ext-idle-notify and idle-inhibit are offered.
- **Suspended:** toplevels not visible on any output (hidden tag,
  covered by a fullscreen window on the same output, outputs off by DPMS,
  session locked) get the xdg-shell v6 `suspended` state; it is cleared
  when shown and a configure goes out only when it changes (X11 windows
  have no equivalent).
- **Input:** keyboard (`[input.keyboard]`; `[[input.keyboard_device]]`
  switches the keymap by libinput device name), pointer, touchpad gestures
  (pointer-gestures-v1 to clients; a horizontal swipe with
  `[input.gestures] tag_swipe_fingers` — and Super unless
  `tag_swipe_super = false` — shows the previous/next tag), touch
  (wl_touch), tablets (tablet-v2), text-input-v3 + input-method-v2 (IMEs
  such as fcitx5), virtual-keyboard-v1, keyboard-shortcuts-inhibit
  (granted; VT switching and Super+Escape, which toggles the inhibitor,
  always reach the compositor), pointer constraints, relative pointer,
  cursor-shape. Cursor theme and size come from `[input.cursor]`
  (default Adwaita 24) and are exported as `XCURSOR_THEME`/`XCURSOR_SIZE`;
  a drawn arrow is the fallback.
- **Other protocols:** xdg-shell, xdg-decoration (server side), layer
  shell, xdg-activation, xdg-foreign v2, xdg-dialog-v1 (modal → floats),
  xdg-toplevel-icon (stored), viewporter, fractional-scale,
  single-pixel-buffer, alpha-modifier, wl_data_device, primary selection,
  wlr-data-control + ext-data-control (clipboard managers),
  ext-foreign-toplevel-list + wlr-foreign-toplevel-management v3
  (taskbars: activate, close, fullscreen), ext-workspace-v1 (tags as
  workspaces: one group per output, activate/deactivate), screen capture
  (`capture.rs`, one render path for both protocols):
  ext-image-copy-capture-v1 with ext-image-capture-source-v1 for outputs
  and single windows (ext-foreign-toplevel handles), and wlr-screencopy v3
  (`screencopy.rs`, outputs; `copy` and `copy_with_damage`) — shm and
  dmabuf, served by the next render pass of the source's output (after
  damage for repeated frames), answered when the GPU fence signals (a
  loop source; the shm readback happens then), never blocking the loop;
  window captures wait while the session is locked; grim,
  xdg-desktop-portal-wlr. wlr-output-management v4 (mode, position,
  transform, scale, adaptive sync, enable/disable — a configuration
  disabling every head fails; `test` validates without effect, `apply`
  is all-or-restore; runtime changes last until the next reload),
  wlr-gamma-control (`gamma.rs`: one control per output, ramp read from
  a regular file without blocking, legacy CRTC gamma ioctl, re-applied
  after modesets, DPMS and resume, linear ramp restored when the
  control goes),
  security-context-v1.
- **Sandboxes:** clients that connect through a security-context socket
  (Flatpak) cannot see layer shell, session lock, data control, input
  method, virtual keyboard, foreign-toplevel list/management, screencopy,
  output management or gamma control, and cannot create nested security contexts.
- **Configuration** `wm.toml` (`rot_core::config::component_from_layers`):
  compiled-in defaults (`apps/rot-wm/data/wm.toml`, installed as
  `/usr/share/rot/wm.toml`) < `/etc/rot/wm.toml` < `~/.config/rot/wm.toml`.
  `[general]` (gaps, border, tags, layouts, `allow_tearing`,
  `render_delay_ms`), `[idle]` (`lock_after`, `dpms_after`,
  `lock_command`, `lock_before_sleep`; schema 2, the old
  `general.dpms_timeout` migrates to `idle.dpms_after`), `[input.keyboard]`,
  `[[input.keyboard_device]]`, `[input.pointer]`, `[input.cursor]`,
  `[input.gestures]`, `[[output]]` (`enable`, mode, scale, position,
  transform, `vrr`), `[[rule]]` (rot-layout `Rule`), `[bindings]` (combo → action
  string; `"none"` unbinds; tree layouts: `split h|v` and `container
  split_h|split_v|tabbed|stacked`, defaults Super+b/v and Super+w/s/e as
  in i3/sway), `[autostart] commands`, `[xwayland]
  enable/scale`. Actions are one typed enum shared by bindings and IPC.
  Reload on the `reload` action or SIGHUP; an invalid file keeps the last
  good config and logs every problem with its key; outputs, keymaps and
  the cursor theme are re-applied. The tag count is fixed per session.
- **IPC:** `$XDG_RUNTIME_DIR/rot-wm-$WAYLAND_DISPLAY.sock` (0600, peer uid
  checked with `SO_PEERCRED`), newline-delimited JSON with `"v": 1`, 64 KiB
  message limit, 1 MiB bounded outgoing queue per client (slow
  subscribers are dropped, never waited for). Requests: `version`,
  `outputs`, `windows`, `tags`, `action`, `subscribe` (`focus`, `window`,
  `tags`, `outputs`). `rot-wm msg` is the client.
- **Session:** `/usr/share/wayland-sessions/rot.desktop` (`Exec=rot-wm`).
  Children get `WAYLAND_DISPLAY`, `XDG_CURRENT_DESKTOP=rot`,
  `XDG_SESSION_DESKTOP=rot`, `XDG_SESSION_TYPE=wayland`,
  `XDG_CONFIG_DIRS` with `/usr/share/rot/xdg` prepended (existing entries
  kept, default `/etc/xdg`), `XCURSOR_THEME`/`XCURSOR_SIZE`, `ROT_WM_SOCK`
  and, once XWayland is up, `DISPLAY`; on DRM the same variables are
  imported into the systemd user manager and D-Bus activation (again when
  `DISPLAY` appears). Start-up order: socket + IPC → backend → environment
  export → XWayland and `rot theme apply` (if `rot` is installed; failure
  is non-fatal) in parallel → `[autostart] commands` once both finished
  (at most 5 s later). Programs are resolved to an absolute path and
  started with an argument vector, never a shell, in their own session
  with a clean signal mask; arguments get only a leading `~`/`~/` and
  braced `${NAME}` expansion from the session environment (`XDG_*_HOME`
  fall back to their defaults under `$HOME`; unset → "" with a warning).
  Programs start through `rot_sys::process::Cmd::detach`.

## System management (`rot`, `rot_core`)

One implementation per concern, shared by the CLI and (later) Settings:

- **`rot_core::step::Step`** is every command Rot proposes on the user's
  behalf: description, argv, `root` (sudo unless already root),
  `interactive` (needs the terminal), and the flag that answers the
  program's own prompt once the user confirmed (`--noconfirm`). `display`
  shows exactly what runs; front ends preview, confirm, then `run`.
- **`rot_core::health`**: ordered checks (`pacman-lock`, `disk-space`,
  `boot-space`, `kernel`, `initramfs`, `boot-entries`, `keyring`,
  `multilib`, `microcode`, `firmware`, `graphics`, `services`, `network`,
  `audio`, `bluetooth`, `disks`, `firmware-updates`, `pacnew`,
  `mirrorlist`, `rot-repo`, `orphans`, `config`), run concurrently,
  read-only and unprivileged (SMART only as root). A finding carries a
  `Fix` (steps) only when the repair is safe, small and idempotent; `rot
  repair` re-runs the check right before and after each fix. Removing
  orphans, flashing firmware and editing pacman.conf stay advice.
- **`rot_core::boot`**: loader (systemd-boot via its EFI variables, GRUB via
  grub.cfg), entries (`bootctl list --json` or, when the ESP is not
  readable, `LoaderEntries`), default, timeout, kernels from
  `/usr/lib/modules/*/pkgbase` against their mkinitcpio preset images and
  entries, ESP and /boot space. Changes: `bootctl set-default|set-timeout`
  (EFI variables) and `grub-set-default` (only with `GRUB_DEFAULT=saved`).
- **`rot_core::snapshot`**: snapper argv and status parsing (create, delete,
  status/diff). Listing and rollback are `rot_storage::snapshot`'s (snapshot
  directory and btrfs layout, also from the live medium); there is no second
  listing. `rot uninstall` runs `rot-install --remove-layer` (`rot_install::layer`);
  removing a whole installation from the live medium is `rot-install --uninstall`
  (receipt-driven, `rot_storage::remove`).
- **`rot_core::backup`**: restic (atomic, deduplicated, encrypted snapshots,
  `check`, retention with one `forget --prune`, local disks and remote
  repositories alike) configured by `rot.toml [backup]` (`repository`,
  `password_file`, `paths`, `exclude`, `keep_daily/weekly/monthly`); every
  snapshot is tagged `rot` so retention never touches others; restores go to
  a new or empty directory only; the daily `rot-backup.timer` is a systemd
  *user* unit, enabled with `rot backup enable`.
- **`rot_core::fmt`**: sizes (binary units), rates, counts, durations,
  "ago", local/UTC dates, RFC 3339 parsing. Every program formats through
  it.
- **CLI exit codes**: 0 success, 1 a command failed, 2 usage errors and
  diagnosed problems (`rot doctor` with an ERROR, a refusal without a
  terminal, an unknown id). The global `--yes` answers confirmations;
  without it and without a terminal nothing prompts and nothing changes.

## Packages

Split Arch packages from one `PKGBUILD` in `arch/pkgbuilds/rot`:

| Package | Contents | Depends on (beyond glibc/gcc-libs) |
|---|---|---|
| `rot-cli` | the `rot` command, completions, man page, update-check timer | pacman, pacman-contrib, fakeroot, sudo, curl, rot-data |
| `rot-data` | catalog, hardware rules, palettes, theme templates | — |
| `rot-branding` | logos and artwork | — |
| `rot-keyring` | Rot package signing key for pacman | — |
| `rot-defaults` | Rot session defaults (`/usr/share/rot/xdg`: `rot-mimeapps.list`, foot) | rot-cli |
| `rot-wm` | compositor, reference `wm.toml`, the `rot` Wayland session | libinput, seatd, mesa, libxkbcommon, systemd-libs, libdrm, rot-data |
| `rot-launch` | launcher and `--dmenu`, reference `launch.toml` | fontconfig, libxkbcommon, inter-font, rot-data |
| `rot-settings` | system-wide settings (Appearance, Displays, Sound, Network, Bluetooth, Power, Windows, Keyboard & shortcuts, Default applications, Users, Login, Updates, About) | fontconfig, libxkbcommon, inter-font, rot-data, rot-cli, dbus (optional: networkmanager, bluez, bluez-utils, wireplumber, pipewire, libpulse, power-profiles-daemon, upower, xdg-utils, rot-wm, accountsservice, polkit, foot) |
| `rot-monitor` | processes, resources, systemd services and journal viewer | fontconfig, libxkbcommon, inter-font, rot-data, dbus, systemd (optional: polkit) |
| `rot-software` | package manager: catalog groups, search, installed, updates, Arch news | fontconfig, libxkbcommon, inter-font, rot-data, rot-cli, pacman, pacman-contrib, polkit, curl (optional: foot, paru, xdg-utils) |
| `rot-explorer` | file manager; registers as the `inode/directory` handler | fontconfig, libxkbcommon, inter-font, rot-data, xdg-utils, shared-mime-info (optional: foot) |
| `rot-clock` | world clocks, alarms, timers, stopwatch; alarms are user timers that start the packaged `rot-alarm@.service` | fontconfig, libxkbcommon, inter-font, rot-data, dbus, systemd, pipewire, sound-theme-freedesktop, tzdata |
| `rot-shell` | per-output bar and notification daemon | fontconfig, wayland, inter-font, rot-data, dbus |
| `rot-install` | installer (TUI, unattended, first boot) | arch-install-scripts, filesystem tools, cryptsetup, efibootmgr, systemd, rot-cli |

Profiles are not metapackages: `rot catalog resolve <profile>` produces
the package list for pacstrap and the installer, so every package stays
individually removable. Installing themes never pulls the compositor;
removing Rot packages leaves a conventional Arch system. The live ISO
carries the Rot packages as a local repository in `/opt/rot/repo` for
pacstrap. `ci/rot-dev.py packages` builds the release PKGBUILDs from
`git archive HEAD`, unprivileged. Every Rot package is listed in exactly
one `rot = [...]` list of the catalog (`rot-cli` group, `[[desktop]] rot`,
`rot-apps`, `rot-installer`); `ci/rot-dev.py check-packaging` fails unless
the PKGBUILD `pkgname` equals those lists, and every rot-ui app package
installs through `_rot_ui_app`.

**Lifecycle.** Install is catalog resolve plus pacstrap or pacman. Update
is `pacman -Syu` only (no partial upgrades); config migrations happen in
memory and a file is rewritten only by a user write. Rollback is
`rot snapshot rollback`; an older binary skips a file of a newer schema,
says so and leaves it untouched. Uninstall is `rot uninstall`
(catalog-driven: `rot_core::catalog::rot_packages`) or
`rot-install --uninstall` (receipt-driven). Files Rot apps create
(`~/.config/rot/*`, `~/.local/state/rot/*`,
`~/.config/systemd/user/rot-alarm-*.timer`) are never removed by package
removal; removing `rot-clock` leaves inert timers, since their service
`rot-alarm@.service` ships in the package.

## Status

Levels: implemented → compiled → unit-tested → packaged → runtime-tested →
hardware-verified → release-ready. Only claim what is recorded here.

| Component | Level | Notes |
|---|---|---|
| rot-sys | unit-tested, VM-tested via rot | `hw` probes ran read-only on an x86_64 NVIDIA host; bounded reads (`read_capped`, `read_tail`, `read_opt` refuses files over 16 MiB), mountinfo parsing and filesystem space are unit-tested |
| rot-core | unit-tested | catalog + validation, layered config (incl. `[backup]`), pacman CLI integration (`--` before names, stale-lock detection, `-T`), profiles; 2026-12-09: `health`, `boot` (bootctl JSON, EFI variables, grub.cfg, presets), `snapshot` (snapper JSON/status), `backup` (restic argv/JSON), `fmt`, `step`, `service` with parser tests on fixtures |
| independent review #1 | done | storage/CLI/rot-sys review: 1 critical (cloned-disk PARTUUIDs), 2 high, 1 medium, 5 low; CLI/rot-sys/profile fixes applied and VM-verified, storage fixes in progress |
| rot (CLI) | packaged, VM-tested | installed with pacman -U in an x86_64 Arch VM: status, doctor, hardware, group add/remove, add, config set/reset/check, theme set/apply, profile export/diff/apply (backups verified), news; argv injection refused. 2026-12-09 (x86_64 UEFI VM, GRUB, btrfs root; binary copied, not yet repackaged): `doctor` (22 checks, ~0.4 s), `repair` on deliberately broken states — stale db.lck (refused while a `pacman` process ran, removed otherwise), failed unit restarted, pacnew merged through `pacdiff --sudo` on a pty, deleted trusted key re-populated, deleted initramfs rebuilt, graphics packages installed with `--yes` without a terminal — each re-checked as fixed; `--dry-run` and `--json`; no terminal and no `--yes` refuses with exit 2. `boot` (GRUB entries as root, ESP behind an automount, set-default refused without `GRUB_DEFAULT=saved`, then `grub-set-default` verified in grubenv; systemd-boot UKI entries read-only on the host), `snapshot` list/create/delete (running/missing refused)/diff/--path, `backup` init (idempotent)/now/list/restore (into a new directory only)/check/enable/disable with the user timer run once, `logs` filters and `--json`, `uninstall` description, package commands' terminal rules. Not yet: systemd-boot `set-default/set-timeout` in a VM, keyring `--init` path, SMART on real disks, fwupd with real updates |
| arch/catalog.toml | verified | 0 problems against Arch, ALARM, asahi-alarm, AUR (2026-12-08) |
| rot-cli/rot-data/rot-branding | packaged, VM-tested | built with makepkg, installed and upgraded in the VM |
| Rot repository + rot-keyring | signing VM-verified; not yet published | Key managed by `ci/rot-dev.py key` in a dedicated 0700 keyring (`~/.local/share/rot-dev/gnupg`), ed25519, expires 2028-12-08 (`key extend`), GnuPG revocation certificate kept there; public key committed in `arch/keyring/` and shipped as `rot-keyring` (populates pacman's keyring like archlinux-keyring). VM 2026-12-09: after the documented bootstrap (`pacman-key --add` + `--lsign-key`) the signed database and packages are accepted, a byte-flipped package is rejected (checksum from the signed DB), a truncated/extended one too. Fresh installs get the key through pacstrap from the medium. Hosting: GitHub Releases `repo-<arch>` via `ci/rot-dev.py publish`; catalog `published = false` until then |
| rot-update-check.timer | VM-tested | sysusers account, sandbox exposure 1.8 (systemd-analyze), writes /var/lib/rot/updates.json read by `rot status`; opt-in |
| snapshots | VM-tested (CLI), rollback unit-tested | one module per concern: `rot_storage::snapshot` lists (reads the snapshot directory, also from the live medium with `--device`) and rolls back (`@` replaced by a copy of snapshot N, kept as `@rot-before-rollback-<stamp>`, kernels reinstalled when `/boot` is separate); `rot_core::snapshot` builds snapper create/delete/diff. `rot snapshot list|create|delete|diff|rollback` is the only front end; rollback needs `--yes` without a terminal and supports `--dry-run`. Rollback has not run in a VM yet |
| rot-theme | unit-tested | Rgba/WCAG, palettes (`rot`, `rot-contrast`), Base16/24 import (all 386 schemes meet contrast minimums; 11 with a non-subtle base01 get a derived surface), template renderer, all `themes/templates/*.in` render |
| rot-storage | unit-tested, VM-verified | planning, digests, revalidation, per-step device checks, step generation, executor and receipts tested against fixture lsblk JSON; independent reviews #1 (fixed) and #2 (in progress); every generated argv form verified on a loop device in an Arch VM (2026-12-09); two complete VM installs (UEFI: btrfs+LUKS2, ext4) executed the storage phase successfully. Not release-ready until review #2 findings are resolved and BIOS/alongside/manual/Apple paths run |
| rot-layout | unit-tested, VM-tested via rot-wm | geometry + snapping (all 12 layout variants × n 1..12 × scales 1–3 fill exactly), manual trees, tag/output/focus state, rules, floating placement; drives rot-wm (master-stack tiling verified on screen in the VM) |
| rot-wm | packaged, VM-tested (first slice) | 2026-12-09, x86_64 VM, virtio-gpu + llvmpipe: starts from a tty1 login via libseat/logind, KMS 1280x800@75, EGL/GLES, IPC (spawn/windows/tags), master-stack tiling with gaps and borders verified on screen with 3 foot windows. Found: focused border not visually distinct, session does not apply rot-defaults (XDG_CONFIG_DIRS) or `rot theme apply`, no cursor theme. Not yet: XWayland and the protocols listed under Compositor. 2026-12-08 (second slice, static only: build, clippy, unit tests; not yet runtime-tested): border colour fix, session environment/`rot theme apply`/autostart, cursor theme, XWayland, the protocols listed under Compositor, dmabuf scan-out feedback, explicit sync, VRR, DPMS. Second slice VM-tested 2026-12-09 (virtio-gpu + llvmpipe): XWayland starts and manages X11 clients (xterm tiled beside foot), grim (wlr-screencopy) and wlr-randr (output management) work, 0 voluntary context switches in 30 s idle. 2026-12-09 (static + unit tests, not yet run in a VM): built-in idle lock/DPMS/lock-before-sleep and logind `Lock`, xdg `suspended`. VM checks pending: `loginctl lock-session` spawns swaylock, idle lock after a short `lock_after`, `systemctl suspend` locks first (inhibitor released on confirmation), Rot Monitor stops sampling on a hidden tag. PSS 125 MB + Xwayland 57 MB — measured with llvmpipe (Mesa software GL maps LLVM into the compositor), so not representative; the 35–50 MB target must be measured on real GPU hardware. Idle/lock VM-checked 2026-12-09: idle lock fires at `idle.lock_after`, logind sleep delay inhibitor is held ("Lock the screen before sleeping"), `loginctl lock-session` locks; found and fixed: a locked session whose locker died refused every new locker (user could never unlock) — now `lock-session` or any key starts a new locker (rate-limited) and it takes over the lock |
| rot-install | VM-tested end to end (one path) | 2026-12-09, x86_64 UEFI VM (OVMF): unattended install of profile standard onto a second virtio disk selected by serial — erase, GPT, ESP, LUKS2, btrfs with 5 subvolumes, zram, pacstrap of 124 packages, systemd initramfs, systemd-boot, services, snapper, receipt — exit 0; the installed disk then booted on a fresh UEFI machine: systemd-boot → LUKS prompt → unlocked → greetd/tuigreet → login → sway session. The installer refused its own system disk. Found and fixed: gpg-agent left by `pacstrap -K` kept /mnt busy (stop step added; verified by a second install — profile minimal, ext4, no encryption — after which `umount -R /mnt` succeeds). Untested: TUI on a real terminal, BIOS/GRUB, alongside Windows, manual, Apple Silicon first boot ; after review #2 fixes (2026-12-09): encrypted btrfs install exit 0, only boot entries the preset builds are written (no broken fallback), /mnt unmounts cleanly |
| rot-text | unit-tested | 2026-12-08: caret motion visits every grapheme boundary (Latin, CJK, combining marks, emoji ZWJ/modifiers) at scales 1/1.25/2; hit-test round trips; RTL Arabic visual movement and hit-testing; mixed-direction selection geometry; wrapping and metrics; drawing clipped, BGRA order, cache hits on redraw; glyph cache stays within its byte budget (LRU). Layout tests skip on machines without any font. Checkpoint E: font enumeration, style builders and feature overrides (see "VideoSurface and fonts") |
| rot-ui | unit-tested (headless) | 2026-12-08: snapping (shared edges, whole-pixel lines), flex/grid math incl. RTL, damage merging, TextEdit, TextArea (see its As built paragraph), exact render tests (button bevel/fill/background at 1–2×, focus ring = accent, pressed recess, separator line widths, checkbox, gapless flex rows at 6 fractional scales, list selection inversion and scrolling, text selection), damage = exactly the hovered widget, focus chain, live token change. Wayland layer (`run`), clipboard, IME and AccessKit compiled only — not yet run on a compositor. 2026-12-08 (second slice, static + headless only): popups (positioner maths with flip/slide, menu panels with keyboard state machine, menu bar F10/Alt, context menus, combo with search), shortcut registry (parse, scopes, conflicts), scrollbars (thumb maths + exact pixels, click-to-page, drag, overlay look), switch/slider/radio/spin box (exact pixels, snapping, clamping, typing), dialogs (button row order, Enter/Esc), tooltips, inotify theme watch (real inotify test, invalid keeps last good). xdg_popup/xdg-dialog/inotify wiring in `run` is compiled only. Checkpoint E: `VideoSurface` placement requests and face overrides headless; the video subsurface wiring is compiled only Pointer routing: an unhandled press of any button bubbles from the hit widget to the first ancestor that uses it (`Widget::claims_press` lets a container go first), enter and leave reach every widget whose subtree the pointer entered or left, and `PointerArea` reports presses, clicks, scrolling and enter/leave as `Event::Pointer(id, tag, PointerEvent)`. `Label` can elide (`Elide::End`/`Middle` through `TextSystem::layout_elided`), carry `Span`s and cap its lines; `ButtonStyle::Compact` is the toolbar look at label width. |
| rot-launch | unit-tested, packaged (PKGBUILD only) | 2026-12-08: desktop-entry parsing (field codes, quoting, locales, visibility, ids/shadowing), ranking, history bound, IPC quoting, config. `--bench` (no window): ~18–28 ms to the first painted frame with 60 entries on an x86_64 desktop, dominated by Fontconfig font enumeration (~20 ms); not yet shown on a compositor. VM-tested 2026-12-09 under rot-wm: starts as a layer-shell overlay via Super+d/IPC, cold start 28 ms to first frame (off-screen bench, guest), PSS 11 MB Shared services (2026-12-09): launching through `rot_desktop::launch`; `launcher.terminal` is gone (schema 2 migration) in favour of the Terminal role. |
| rot-settings | unit-tested (headless), packaged (PKGBUILD only) | 2026-12-09, live-pages slice (not yet run on a compositor or against real services): **Displays** (wlr-output-management-v1 client on rot-ui's own connection and loop through `Wire` (no thread; bound at startup); per output enabled, mode, scale presets 1 to 2 plus a custom spin, x/y position, rotation, edited as a draft; Apply = `test` then `apply`, then a MessageDialog "Keep these display settings?" that reverts to the previous settings by itself after 15 s, on Revert and on quit; Save merges the running layout into `[[output]]` of wm.toml through the validated store, keeping other keys such as vrr), **Sound** (`pw-dump` JSON for devices, streams and defaults, `wpctl` for volume and every action, live through the shared `pactl subscribe` supervisor), **Network** (NetworkManager over D-Bus: devices with state and IP, Wi-Fi scan/connect/disconnect/forget, WPA/WPA3 password dialog whose secret goes only into `AddAndActivateConnection`, enterprise and WEP show "connect with nmtui or nmcli", airplane mode through the radio switches), **Power** (power-profiles-daemon radio, UPower battery summary, `idle.lock_after`, `idle.dpms_after` and `idle.lock_before_sleep` as validated wm.toml settings) and **Default applications** (`xdg-mime query default`/`default` per role, candidates from desktop entries declaring the MIME type, parsed by rot-desktop) and **Bluetooth** (BlueZ through `org.freedesktop.DBus.ObjectManager` on the system bus: adapter power and visible switches, scan start/stop with devices appearing live from InterfacesAdded/Removed and PropertiesChanged, a group per device with type text, paired/connected state and `Battery1` percentage, pair, connect, disconnect, trust switch and remove; pairing agent `org.bluez.Agent1` served on the system bus with capability KeyboardDisplay: confirmation dialog with the passkey, PIN and passkey entry dialogs, DisplayPasskey/DisplayPinCode in the status line, Cancel closes the dialogs, service authorization and unsolicited authorization refused; one adapter (the first) is shown; a missing bluez service is one line; tests: object tree to model from a fixture, the agent's request state machine, the agent over a private dbus-daemon, page model and app events; VM and real-hardware checks pending). Live pages are data too (`Kind::Pick/Level/Flip/Do` carrying an `Op`); D-Bus backends (NetworkManager, power-profiles-daemon, UPower, BlueZ) are services of ONE worker thread (`backends/bus.rs`) that owns one system-bus connection without executor threads (`rot_desktop::abus`: backoff, `NameOwnerChanged` owner watching, one log line per change), started when the first of those pages opens, each feed when its page is first shown; actions run as tasks on that connection and report `Update::Done` through the `Waker`; `pactl subscribe` keeps its own supervisor; a page whose service is missing shows one line. The old blocking D-Bus backend layer is gone (rot-desktop `backend` keeps `Backoff`, `Reporter` and the pactl supervisor); expected threads: idle 4 as before, plus the bus worker and the async-io reactor once a D-Bus page was opened (before: four threads per blocking backend, plus one more per action). Tests add the pw-dump fixture, NetworkManager flag/state/AP mapping, output-config to wm.toml round trip, the apply/confirm/revert state machine, scale/mode validation, xdg-mime candidate selection and event-level app tests for each page. The Wi-Fi password dialog uses `TextInput::password()`; the 15 s auto-revert closes the Keep dialog with `Ui::close_dialog`. Limits: rot-wm refuses to disable an output (`wm-output-disable`). VM checks pending: all five pages against a live session. Earlier, first slice, static + headless only (not yet run on a compositor): data-driven pages (Appearance → `rot.toml [appearance]` via `set_key`/`unset_key` + `rot theme apply`; Windows and Keyboard → `wm.toml` user layer + IPC `reload`; Updates → `updates.json`, update timer via pkexec, `rot news`; About → `rot status`/`rot hardware`/meminfo with Copy), cross-page search (label, keywords, description, page), writes only changed values (choosing the default removes the override), per-setting Reset, validation of the whole resulting file before it replaces the old one (`rot.toml` through rot-core's schema + rot-theme, `wm.toml` through `rot_wm::validate_layers`: semantics and xkb keymaps, over the defaults and `/etc/rot/wm.toml`). Every subprocess (`rot theme apply`, `rot news/status/hardware`, pkexec, xdg-open) runs on a worker thread and reports through rot-ui's `Waker`: the button/switch shows a disabled "Working…" until the result arrives, a saved setting shows "Applying…" (applies per target never overlap; one more run follows if it changed meanwhile), quit waits for work in flight (a second Ctrl+Q forces it). SpinBox and typed values write once after 300 ms without change (`debounce.rs`, timer-free state machine; leaving the page, searching or quitting flushes). wm.toml has no focus-follows-mouse key, so none is offered. Tests: search/filter model, value conversions and TOML → control → TOML round trips in a temp config dir for Appearance, Windows and Keyboard, `updates.json`/news/About parsing, event-level app tests (write, reset, refuse invalid, debounce, busy states, quit with work in flight, search, Alt+Up/Down), wm.toml validator refusals and an off-screen layout + paint of three pages. **Users** (2026-12-09, headless + private-bus tests, not yet run in a VM): human accounts from `getent passwd` (UID 1000 to 59999) with `wheel` membership as Administrator; the current user changes the full name (AccountsService `SetRealName`, polkit asks) and the password (a `foot -e passwd` window: AccountsService `SetPassword` needs a crypt hash and admin rights and a pty around `passwd` is fragile, so Settings never handles a password); other accounts get an Administrator switch (`SetAccountType`, no self-demotion) and Remove (`DeleteUser`, home kept, confirmation dialog); Add user (`CreateUser`, standard, no password); all on the one D-Bus worker (`Svc::Users` reports whether AccountsService is installed or activatable); without it every control becomes the exact `chfn`/`useradd`/`userdel`/`gpasswd` command and nothing privileged runs. **Login** (greetd/tuigreet as the installer wrote `/etc/greetd/config.toml`): default session from `wayland-sessions` and `xsessions` (X11 through tuigreet's `startx /usr/bin/env` wrapper), switches for time, remember user, remember each user's session and asterisks, every other tuigreet option and every other key kept; a change is applied to the parsed file, validated (TOML, `default_session` command and user, tuigreet, `terminal.vt`, no `initial_session` added), written to a 0600 file in a fresh 0700 temp directory and installed with `pkexec install -m 644` (argv, no shell; without pkexec the exact `sudo install` command is shown and the file kept); automatic login is not offered, and an existing `[initial_session]` is only reported. Focus fix: Alt+Up/Down and sidebar clicks leave the focus on the sidebar (it used to be lost when it was inside the rebuilt page, so Tab restarted at the menu bar); the next Tab reaches the search field and then the first control of the page. Tests: focus order after switching, passwd/group parsing, AccountsService calls against a fake service on a private dbus-daemon (and the missing-service message), greetd read, model, write round trip, validation and the staged-file permissions, page models and event-level dialogs. VM checks pending: Users against a real accountsservice (add, rename, admin switch, remove; polkit prompt), `foot -e passwd`, Login write through pkexec on an installed system (and that tuigreet shows the new default session and X11 wrapper). Unlisted until implemented: Storage (gap row). VM smoke-tested 2026-12-09 under rot-wm: opens as a managed window (org.rot.Settings), PSS 14.7 MB. Interactive keyboard pass 2026-12-09 (QEMU `sendkey`/wtype, text and OCR checked): Windows gap (Alt+Down, Ctrl+F search, spin box) writes wm.toml and rot-wm logs the reload; Appearance mode and palette write rot.toml and run `rot theme apply`; Power profile reaches power-profiles-daemon; Default applications changes `xdg-mime query default`; Displays scale 1.5 Apply reverts by itself after 15 s, Keep keeps it, Save writes `[[output]]`; F10 and Alt+F open File, Quit closes. Found and fixed: focus lost on every page rebuild, SpinBox rounding 1.5 to 2.00, controls scrolled out of view unreachable by Tab (Save), pactl stderr counted as the sound server answering. Not yet run: Sound/Network/Bluetooth pages against live services (no audio device, Wi-Fi or Bluetooth in the VM), Network password dialog Shared services (2026-12-09, headless only): Default applications reads and writes `mimeapps.list` through `rot_desktop::mime` (no `xdg-mime`) and gains the Terminal role (`rot.toml [desktop] terminal`); Power, Network and Sound use the shared UPower/NetworkManager readers and `pactl subscribe` follower; password change opens `passwd` in that terminal. Ported to rot-ui v2 (2026-12-09, headless): every category is a persistent `SidebarStack` page (a page is rebuilt only when its shape changes, otherwise values and enabled states update in place; search results are one more page), `StatusBar`, standard menu and `[keys]` from `settings.toml` with live reload, tagged dialogs with `DialogResult` form values (no shared password buffers), `Waker::spawn_job`/`send_latest` for workers and backend feeds, `rot_core::fmt` and `Recorded`. |
| rot-monitor | unit-tested (headless), packaged (PKGBUILD only) | 2026-12-09, first slice (not yet run on a compositor or against a real systemd): **Processes** (rot-ui `Tree`/`Table` over /proc: pid, name, user, state, CPU % from utime+stime tick deltas, memory as PSS for the on-screen rows of the user's own processes else RSS, threads, command; flat or by parent, sort, Ctrl+F filter, collapse state kept; unchanged rows are not repainted; context menu Stop/Kill (confirmation naming the processes)/Suspend/Continue; only the user's own processes are signalled, for others the exact `sudo kill -SIG pid...` is shown and can be copied), **Resources** (CPU total and per core, RAM, swap, load, network and disk rates per device, amdgpu `gpu_busy_percent`, hwmon temperatures; read-only painter meters), **Services** (org.freedesktop.systemd1 over `rot-desktop::abus` for the system and user manager; unit list with load/active/sub/enabled, type and text filter, Start/Stop (confirmed)/Restart/Enable/Disable with interactive polkit authorization; list follows `Subscribe`, `UnitNew`/`UnitRemoved`/`UnitFilesChanged` and unit `PropertiesChanged`), **Logs** (`journalctl -o json --follow -n 500`, 20k-entry ring, priority/unit/text filter, pause/resume, Ctrl+C copies the selected lines, colours from tokens). `monitor.toml` (tab, interval, tree, PSS, buffer, keys). rot-ui additions: `Table::with_context_menu` (the table opens its own menu after selecting the row) and `Event::Visible` (xdg-toplevel `suspended`). Tests: /proc stat/status/statm/smaps_rollup/passwd, meminfo, net/dev, diskstats, loadavg and cpu parsers on fixture text, CPU delta maths, forest building (orphans, cycles), tree/flat order, in-place row change detection, journal JSON parsing and bounded store, unit-state mapping, signal permission rule, config. Cost: threads exist only on demand: sampler (after the first Processes/Resources sample is wanted; blocks without a timer while hidden or on another tab), D-Bus worker (only while Services is shown and the window visible), journal reader (from the first Logs view; wakes the UI only while Logs is shown). VM smoke 2026-12-09 under rot-wm: 5 threads, PSS 14 MB, < 10 ms CPU per 10 s on the Processes tab at 1 s refresh |
| rot-software | unit-tested (headless), packaged (PKGBUILD only) | 2026-12-09, first slice (not yet run on a compositor, no transaction ever run): **Groups** (catalog categories and groups for this platform with installed / partly installed / not installed and counts; Enter opens a group: packages with source arch/rot/platform/aur, install state, per-package check (Enter toggles), Install selected, Remove group (not for required groups), details pane), **Search** (`pacman -Ss` through rot-core; Install/Remove on the multi-selection), **Installed** (explicit packages from `-Qei`, filter; Orphans from `-Qdti` with Remove orphans), **Updates** (`/var/lib/rot/updates.json` or a fresh `checkupdates` on demand; unread Arch news (`rot_core::news`) above the list, Enter opens a link; Update system = full `pacman -Syu`). Details pane = `-Qi` or `-Si` fields. **Transactions**: every change opens a review pane first: `pacman -S --needed / -Su / -Rs --print --print-format %n
| rot-software | unit-tested (headless), packaged (PKGBUILD only) | 2026-12-09, first slice (not yet run on a compositor; no transaction has ever been run): **Groups** (catalog categories and groups for this platform with installed / partly installed / not installed and counts; Enter opens a group: packages with source arch/rot/platform/aur, install state, per-package check (Enter toggles), Install selected, Remove group (not for required groups), details pane), **Search** (`pacman -Ss` through rot-core; Install/Remove on the multi-selection), **Installed** (explicit packages from `-Qei`, filter; Orphans from `-Qdti` with Remove orphans), **Updates** (`/var/lib/rot/updates.json` or a fresh `checkupdates` on demand; unread Arch news (`rot_core::news`) above the list, Enter opens a link; Update system = full `pacman -Syu`). Details pane = `-Qi` or `-Si` fields. **Transactions**: every change opens a review pane first, computed with `pacman -S --needed / -Su / -Rs --print --print-format '%n %v %r %s'` (read-only, no root, dependencies included; for system upgrades the rows are merged with `checkupdates`, because `-Su --print` reads the possibly stale local sync database); nothing runs until the user confirms that preview. The confirmed transaction runs as `pkexec pacman ... --noconfirm --noprogressbar -- names` on a worker, its output streamed into the log pane (no pty). With updates pending, Install defaults to "Update system and install" (`-Syu` plus the packages; "Install without updating" is a second, warned choice and re-previews); `-Sy` alone never exists (rot-core `Transaction` argv rules: names after `--`, invalid names refused). db.lck present or reported by pacman: a clear message; no pkexec: the exact `sudo pacman ...` command is shown; polkit refusal (126/127) says nothing was changed. Quit and view changes are refused while pacman runs. AUR packages carry "AUR - user-maintained, unreviewed"; install = `foot -e paru -S -- names` (paru shows the PKGBUILD); in a group install the pacman part runs first, then paru. rot-core additions: `Transaction::preview_argv`/`preview`/`argv_with`, `installed_info`, `is_locked`, `lock_error`, `news::filter_unread`. Tests: preview parsing, merge with checkupdates, -Si/-Qi fixtures, pkexec/-Syu/`--` argv and refusals, paru argv, group state, updates.json, news filter. VM checks pending: a real install, remove and `-Syu` through polkit with the log stream, db.lck message, pkexec cancelled, paru terminal, orphans, news with network |
| rot-explorer | unit-tested (headless), packaged (PKGBUILD only) | 2026-12-09, first slice (not yet run on a compositor): window with menu bar (File/Edit/View/Go/Help), toolbar (back/forward/up, breadcrumbs that become the location field on Ctrl+L), sidebar (Home, `xdg-user-dirs`, Trash, mounted filesystems from `/proc/self/mountinfo` filtered to real devices and removable media and refreshed when the mount table changes, GTK bookmarks from `~/.config/gtk-3.0/bookmarks` with Ctrl+D add/remove), the folder as a rot-ui `Table` (name with `/ @ *` markers, size, modified, type from shared-mime-info globs; natural-order sort, folders first), status line (items, hidden, selection size, free space). Listing on a worker in chunks, one inotify watch with a pure `Batcher` (60 ms quiet, 300 ms maximum, more than 2000 names or an overflow become a relist), 100k-entry model tested. File operations on a worker with progress, Cancel, conflict dialog (replace / skip / keep both, each for all): copy keeps mtime and permissions, writes under a temporary name and renames, recreates symlinks, refuses a folder into itself; move renames or copies and deletes across filesystems; delete never follows links; Trash per the freedesktop.org specification (`.trashinfo`, collisions, `$topdir/.Trash/$uid` or `.Trash-$uid` on other filesystems, copy fallback into the home trash), Restore, Empty with a confirmation naming the count. Clipboard offers `text/uri-list`, `x-special/gnome-copied-files` (copy or cut) and the paths as text, and pastes from any of them (interoperates with Nautilus/Thunar/Dolphin); open with the `xdg-mime` default through rot-desktop entries started detached (fallback `xdg-open`), Open With submenu, Open terminal here, Properties (recursive size on a worker). `explorer.toml`. Tests use temp dirs only. Properties of a folder updates the size in place (`Ui::update_dialog`); `explorer.single_click` activates on one click (`Table::single_click`). Open/Open With expand `Exec` field codes through `rot_desktop::Entry::command`. Not done: see the `explorer-*` gaps. VM smoke 2026-12-09 under rot-wm: opens a 20k-entry folder at PSS 24 MB, 6 threads; registered handler for inode/directory Shared services (2026-12-09, headless only): file types, default applications, Open With and launching come from rot-desktop (`mime`, `launch`); `explorer.terminal` is gone (schema 2 migration), Open Terminal Here uses the Terminal role. | 2026-12-09, rot-ui v2 port: standard menu bar and `[keys]` KeyMap with live reload (`explorer.toml`, `explorer.view`), Toolbar, Breadcrumbs, SearchField name filter (Ctrl+F), details table and IconGrid over one shared model (Ctrl+1/2) with theme icons by file type, in-place rename by Table cell editing (F2; a dialog in the icon view), StatusBar with progress and Cancel, tagged dialogs, app clipboard (`Ui::set_clipboard`/`paste_as`), `open_menu_at` context menus, `spawn_job`/`send_latest` workers, `rot_core::fmt`; the Host/Mirror widgets and local fmt are gone; names carry no `/ @ *` markers (the Type column says link or program).
| rot-clock | unit-tested (headless), packaged (PKGBUILD only) | 2026-12-09, first slice (not yet run on a compositor, no systemd unit ever started): **World** (every IANA zone from `tzdata.zi` with `zone1970.tab` notes in a searchable chooser, offset text, day/night, Alt+Up/Down reorder, ticks aligned to the minute or second), **Alarms** (time, repeat days, label, snooze, ring length, on/off; table sorted by next ring; each enabled alarm is `~/.config/systemd/user/rot-alarm-<id>.timer`/`.service`, written by a pure planner that is reconciled at start and after every change; missed one-shot alarms are settled), **Timers** (presets, custom h/m/s, rows with progress; a running timer is a transient `systemd-run` unit, restored after a reboot), **Stopwatch** (laps against best, copy as text), `--ring` mode (notification Stop/Snooze, `pw-play` loop, snooze via `systemd-run`), preferences dialog (WakeSystem= is probed before it is turned on). Tests: unit-file text, `OnCalendar=`, reconcile plan, recurrence incl. DST, timer and stopwatch math, state store and locking, zone parsing |
| rot-shell | packaged, VM-tested | Per-output bar (tags via ext-workspace, focused title, clock with calendar popup, battery/UPower, volume/PipeWire, network/NetworkManager) and org.freedesktop.Notifications daemon with DND IPC, on rot-ui `run_multi`. VM 2026-12-09 under rot-wm: autostarts instead of waybar/mako, PSS 15 MB, notifications delivered, survives a PipeWire restart with the volume module recovering by itself (backoff + NameOwnerChanged). A zero-size viewport protocol error in rot-ui that killed it was found and fixed in the VM. Not yet exercised: hot-plug, calendar popup interaction, fractional scale. After moving to rot-ui's single connection (2026-12-09): runs without protocol errors; 19 threads. D-Bus consolidated (2026-12-09, headless only, not yet run in the VM): UPower, NetworkManager, the Notifications server and the tray share one system-bus and one session-bus connection built without zbus executor threads (`rot_desktop::abus`) and driven, together with the `pactl subscribe` reader, by one worker thread; expected threads: UI loop, bus worker, async-io reactor, control socket = 4 (plus short-lived `wpctl` readers). StatusNotifierItem tray (right, before volume): owns `org.kde.StatusNotifierWatcher` when free (takes over when the owner leaves) else registers as a host; icon from the named icon (config `tray.icon_theme`, then inherited themes, hicolor, pixmaps; PNG) else the `IconPixmap` closest to the bar height × scale; tooltip, Passive hidden, NeedsAttention outlined in the urgent colour; left `Activate`, middle `SecondaryActivate`, right (or left for `ItemIsMenu`) a dbusmenu popup (labels, mnemonics, separators, check/radio, submenus, enabled/visible, `Event(clicked)`, `AboutToShow`, `LayoutUpdated`); live add/remove. Tested against a private `dbus-daemon` (item registration → UI message with menu → click back). VM checks to do: thread count in `/proc/<pid>/task`, a real tray app (nm-applet, blueman, Steam) and its menu, watcher already owned by another host, bus restart. Tray + shared D-Bus VM-checked 2026-12-09: 7 threads (was 19; target ≤5 — check short-lived wpctl readers), PSS 15 MB, nm-applet registered with rot-shell's StatusNotifierWatcher Shared services (2026-12-09, headless only): battery, network and volume readers and the icon theme lookup are rot-desktop's; `tray.icon_theme` is gone (schema 2 migration) in favour of `rot.toml [appearance] icon_theme`. Rebuilt on rot-ui widgets (headless only, not yet run in the VM): the bar is a per-output `Ui` (grid of left, centre and right groups; compact `Button` tags, `Label` title and readings, `Icon` tray), notifications are `Rc<Notification>` cards with a 1 px separator or urgent frame, the calendar is `DateGrid` in a `WidgetPopup`, tray icons go through the image store (SVG works, pixmaps are `Image::from_rgba`) and tray menus open from the `AboutToShow` answer; the clock text is `rot_core::locale::strftime` over jiff; pointer input arrives as `PointerArea` events. |

### Audit ledger

Every crate, app and tool gets a full independent read (all files, not
just recent diffs) at least once per milestone, oldest first, checking
for dead code, duplicated logic, weak architecture, debt, robustness and
safety. Findings are fixed by refactoring, not special cases. The
auditor updates this table. Mechanical checks run in CI on every change:
clippy `-D warnings` (with `unwrap_used`/`expect_used`/`panic` denied in
non-test code once the current wave lands), `cargo machete` (unused
dependencies), `check-gaps`, `mypy --strict`.

| Component | Last full review | By | Notes |
|---|---|---|---|
| rot-storage | 2026-12-09 | independent reviews #1, #2 | all findings fixed |
| rot-install, apps/rot-install | 2026-12-09 | independent review #2 | all findings fixed |
| rot-sys | 2026-12-08 | review #1 (process, fsutil, lock) | hw/ not reviewed |
| rot-core | 2026-12-08 | review #1 (pacman, config, profile) | catalog, hardware, news not reviewed |
| apps/rot (CLI) | 2026-12-08 | review #1 (pkg, profile, theme, sys) | doctor not reviewed |
| rot-ui | 2026-12-09 | Opus app review | platform v2 in progress Pointer routing: an unhandled press of any button bubbles from the hit widget to the first ancestor that uses it (`Widget::claims_press` lets a container go first), enter and leave reach every widget whose subtree the pointer entered or left, and `PointerArea` reports presses, clicks, scrolling and enter/leave as `Event::Pointer(id, tag, PointerEvent)`. `Label` can elide (`Elide::End`/`Middle` through `TextSystem::layout_elided`), carry `Span`s and cap its lines; `ButtonStyle::Compact` is the toolbar look at label width. |
| rot-settings, rot-monitor, rot-explorer, rot-shell, rot-launch | 2026-12-09 | Opus app review | hotfixes merged; platform adoption in progress |
| rot-wm | never | — | owner agent hardening in progress |
| rot-layout, rot-theme, rot-text, rot-desktop, rot-software | never | — | |
| ci/rot-dev.py, arch/ (PKGBUILD, catalog, systemd, iso) | never | — | |

### Gaps

Every `ROT-GAP(<id>)` marker in the code has a row here, and every row has
at least one marker (checked by `ci/rot-dev.py check-gaps`).

| Id | Component | Missing |
|---|---|---|
| alt-desktop-themes | rot-theme / rot-defaults | Packaged integration of the generated themes into alternative desktops (include snippets per desktop), GTK 3/4 and Qt themes, Openbox themerc |
| install-shared-esp-loader | rot-install | With a shared ESP (XBOOTLDR layout) Rot writes no `loader.conf` (systemd-boot reads it only from the ESP): the default entry and the boot-menu editor setting follow the existing one; only the menu timeout is set (EFI variable) |
| wm-tearing-async | rot-wm | `wp-tearing-control` hints and `general.allow_tearing` are recorded but frames stay vsynced: Smithay's `DrmCompositor` (0.7 and git master 2026-12-08) has no async page flips; upstream PRs #1335, #1948, #2276 are unmerged |
| ui-menus | rot-ui | searchable command palette, menu/split buttons (menu bar, menus, submenus, context menus are built) |
| ui-toolbars | rot-ui | stand-alone toggle and icon buttons; keyboard navigation inside a toolbar (pointer-only; its commands have shortcuts). `Toolbar` and `StatusBar` are built |
| ui-containers | rot-ui | docking, group box, expander (`Tabs`, `SidebarStack` page stacks and `SplitPane` are built) |
| ui-dialogs | rot-ui | no font picker (`FileDialog` and the in-app `ColorButton` picker are built) |
| ui-inputs | rot-ui | range (two-thumb slider), font picker, key-binding capture (`SearchField`, `FindBar`, date/time and colour inputs are built; files: `FileDialog`) |
| ui-data-views | rot-ui | drag-reordering of columns (`Table`, `Tree`, `IconGrid` and `Breadcrumbs` are built, with in-place cell editing) |
| ui-feedback | rot-ui | notifications, banners, empty/error states (progress, level meters, sparklines and line charts are built) |
| ui-rich-text | rot-ui | rich text view (`TextArea` is the multi-line and code editor; `Canvas`, `ImageView`, `FindBar` and `Matcher` are built) |
| ui-dnd | rot-ui | drag and drop as a source (widgets cannot start a drag; drop targets are built: `Ui::accept_drops`, `Event::Dropped`) |
| ui-accessibility | rot-ui | text fields export value only (no AT-SPI Text caret/selection), list rows and table rows/cells only while visible (counts and real indices are exported; no select/expand/sort/scroll actions on tables), no announcements; only the main window is exported (not popups, tooltips or dialogs) |
| launch-actions | rot-launch | no desktop actions (`[Desktop Action …]` groups; rot-desktop does not parse them yet) |
| settings-storage | rot-settings | Storage page: disks, mounts, usage (needs rot-storage views and the Explorer table widgets) |
| settings-binding-editor | rot-settings / rot-ui | compositor shortcuts are listed and edited in wm.toml ("Edit in wm.toml"); in-app rebinding needs rot-ui's key-binding capture (ui-inputs) |
| shell-notification-center | rot-shell | the bounded in-memory history exists but no panel shows it (nor IPC to list it) |
| shell-ext-toplevel-list | rot-shell | titles come from wlr-foreign-toplevel only: ext-foreign-toplevel-list has no activated state and its handles cannot be matched to wlr ones |
| explorer-views | rot-explorer / rot-ui | Thumbnails of images and documents (icons come from the theme by file type; no thumbnail cache) |
| explorer-archives | rot-explorer | Browsing, extracting and creating archives |
| explorer-storage | rot-explorer / rot-storage | Disk usage view and partitions view |
| explorer-panes | rot-explorer | Tabs and split or dual pane (rot-ui has closable `Tabs` and `SplitPane`; Explorer does not use them yet) |
| explorer-search | rot-explorer | Search by content and in the folder tree (the name filter narrows the folder shown) |
| explorer-mounting | rot-explorer | Mount, unmount and eject of unmounted or removable devices (udisks2); only filesystems that are already mounted are listed |
| ui-config-io | rot-ui, rot-settings | `rot_ui::load_config` reads the app's config file on the UI thread at start and on a watcher event, and Settings reads its config layers before the first frame; every later read and write (settings, display layout, update state, catalog, sampling) is a worker job. Moving these last reads to a worker needs a loading state before the first frame |
| core-rss-figure | rot-monitor, rot-settings | The budget is RssAnon <= 40 MiB idle at 1280x800. Not measured: in the next VM step start each app under a nested compositor at 1280x800, leave it idle on its first page for 60 s, quit it with `ROT_UI_STATS=1` and record the `RssAnon` of the exit line for both apps in Status |
| ui-a11y-delta | rot-ui | Incremental accessibility updates are covered by unit tests. Not measured: in the next VM step run Orca (or `accerciser`) against Monitor's Processes tab at a 1 s refresh and confirm from AT-SPI event traffic that rows update without the whole tree being re-sent |
| monitor-gpu-fdinfo | rot-monitor | GPU busy % only where the kernel exposes `gpu_busy_percent` (amdgpu); i915, xe, nouveau and NVIDIA need DRM fdinfo of every client |
| ui-selection-all | rot-ui | Table select-all stores one key per row; represent it as an inverted set for very large models |
| software-flatpak | rot-software | Flatpak applications (list, install, update through the `flatpak` CLI and portals) are not offered; pacman and AUR only |
| software-aur-search | rot-software | AUR packages appear only through catalog groups (install = `foot -e paru -S`); searching the AUR and showing AUR details needs an RPC client, not paru screen-scraping |
| software-ratings | rot-software | No screenshots, ratings or AppStream metadata: Arch repositories carry none, and pacman descriptions are all there is |

### Next (2026-12-09)

Paused branches are merged. In flight, as Sonnet builders working from Opus plans:
- rot-ui gap checkpoints A–D (`docs/plans/rot-ui-gaps.md`);
- the core (`docs/plans/core.md`): rot-base, the rot-text engine, `Env`, the taffy layout engine, the paint pipeline, the frame clock and the shell rebuilt on toolkit widgets. It runs first and supersedes ux-cohesion WP2 and WP10;
- UX work packages (`docs/plans/ux-cohesion.md`, with `docs/DESIGN.md` as the contract);
- the new apps, in the batches `docs/plans/README.md` implies.

The indexing-lint carve-outs (`ROT-GAP(indexing-lint)`) are closed per crate whenever an app or toolkit package touches that crate.
