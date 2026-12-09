# Wave 2: clean code, customization, distribution, applications

Base: `arch-foundation` at `58617b9`, with the core rebuild merged
(`docs/plans/core.md` C1–C12). This wave is the only active plan. It
supersedes the open work packages of `docs/plans/ux-cohesion.md` (WP4–WP9
and the rest of WP11). Where it disagrees with an app plan, the app plan
wins: the app plans were revised against the real API for this wave.

## 0. How to run this wave

- Phases run in order. A phase has at most two lanes, **A** and **B**,
  and the two packages in a phase never touch the same file. Merge both
  lanes, then start the next phase.
- One Sonnet builder per package. One Opus review per phase, after the
  merge. The review reads the whole diff against this plan and the
  standing rules, and sends fixes back to the same builder.
- No package starts work that is not in its brief. A builder who finds a
  problem outside its files names it in the report and does not touch it.

### Standing rules (every package; the briefs say "Rules R")

1. **Refactor, do not patch.** If a shared crate does something badly or
   twice, fix it there and delete the copies. The report names the code
   that was removed.
2. **One path per concern.** Use the canonical path in §1. After phase 2,
   clippy rejects the other paths. Do not silence a lint unless this plan
   names the place: no new `#[allow]` or `#[expect]` anywhere else.
3. **No hard-coding.** Colours, fonts, spacing, sizes and durations come
   from tokens, `Metrics` and `TextRole`. Defaults, ranges and choices
   come from the component's schema file (after phase 7). Content
   measures are the only literals allowed (DESIGN §1).
4. **No stubs.** Leave nothing silently unfinished. Anything you leave
   out gets a `ROT-GAP(<id>)` marker at the exact place, plus a row in
   the ARCHITECTURE Gaps table. Each app plan lists its allowed gaps.
5. **Comments describe the code as it is now.** No history, no plan or
   package ids, no "was", "now" or "no longer", no "replaces X". Those
   belong in commit messages. `ci/rot-dev.py check-comments` enforces
   this after phase 3.
6. **The build stays green.** At the end of every package
   `cargo check --workspace` and
   `cargo clippy --workspace --all-targets -- -D warnings` pass, and
   `cargo test` passes for the crates the package touched. Run the test
   suite once, at the end. No test loops, VMs, screenshots or sub-agents.
   If the same failure happens twice, stop and report it.
7. **ARCHITECTURE.md** changes in the same commit as the code that
   changes a boundary. A package deletes only its own Gaps rows. A merge
   conflict between deletions of neighbouring rows is resolved by keeping
   both deletions.
8. **Report** in at most 15 lines:
   - commits;
   - what was deleted or replaced;
   - Gaps rows opened and closed;
   - anything found outside your files.

## 1. Canonical paths (what phase 2 makes the only ones that compile)

| Concern | Canonical path | Rejected (clippy `disallowed-*` or rustc lint) |
|---|---|---|
| Starting a process | `rot_sys::process::Cmd` (`capture`, `stream`, `run_attached`, `spawn_lines`, `detach`) | `std::process::Command::new`, type `std::process::Command` |
| Waiting | `Waker::send_after`, `Cx::set_timer`, `CancelToken::wait_timeout`, `rot_core::watch::Batcher` | `std::thread::sleep` |
| Writing a file | `rot_sys::fsutil::atomic_write` | `std::fs::write` |
| Reading a whole file | `rot_sys::fsutil::{read_opt, read_capped, read_bytes_capped, read_attr}` (bounded) | `std::fs::read_to_string`, `std::fs::read` |
| Home and XDG directories | `rot_sys::fsutil::{home, xdg_config_home, xdg_state_home, xdg_data_home, xdg_cache_home, xdg_runtime_dir}` | `std::env::home_dir`; `"HOME"` and `"XDG_*_HOME"` string literals outside rot-sys (`check-canon`) |
| Wall-clock time and dates | `jiff` through `rot_core::locale` (`now()`, `CivilDate`, `strftime`) | `std::time::SystemTime::now`, `libc::{time, localtime_r, gmtime_r, mktime, strftime, tzset, clock_gettime}`, any `chrono` type (`allow-invalid`) |
| Intervals | `std::time::Instant` | — |
| Watching files and mounts | `rot_core::watch` (`Watcher`, `Batcher`, `MountWatch`) | `libc::inotify_*` outside rot-sys |
| Logical px to physical px | `rot_base::{px, hit_px, snap, line_px}`; steps of a value: `rot_base::round_step` | `f32::round`, `f64::round` |
| OS calls (`libc`, `unsafe`) | `rot-sys` modules (plus `rot-base`'s allocator and `rot-wm`'s DRM/EGL) | rustc `unsafe_code = "deny"` in the workspace; `libc` is a direct dependency only of rot-sys, rot-base and rot-wm (`check-canon`) |
| Configuration | `rot_core::schema` + `rot_core::config` (from phase 5) | per-app hand-written range/choice checks |

---

## Owner decisions

- Licensing is not a constraint. Choose the most widely supported option
  with the fewest dependencies and the most functionality.
- Format breadth is a requirement: images (P1), media (libmpv/ffmpeg) and
  documents (MuPDF) should open what users actually have.
- Calendar parses iCalendar and expands RRULE itself on jiff
  (`docs/plans/calendar.md`), with no chrono anywhere.
- No legacy or unused files. A6 also deletes any unreferenced file it finds.
- **D0, dependency audit (phase 3b, alone, after A5/A6).** Inputs are
  `cargo tree -d`, `cargo tree -e normal` per binary, `cargo machete` and
  `cargo bloat --crates` on rot-ui, rot-wm and rot-shell where that tool is
  installed. Remove duplicate versions by unifying them. Replace any heavy
  crate used for a small need with std or with a crate already in the tree;
  list each change with its reason in the commit. Drop unused features
  (`default-features = false` throughout). No `chrono`, `time`, `dirs`,
  `nix`, `lazy_static` or `once_cell` (std has `LazyLock`/`OnceLock`).
  Record the dependency count and the release sizes of rot-ui consumers
  before and after in ARCHITECTURE Status. Acceptance: clippy, the
  workspace tests and `cargo machete` all pass, and `cargo tree -d` shows
  no duplicates that the work could have unified.

## Batch plan (supersedes the phase table)

Up to four builders per batch. Packages in a batch may touch shared files;
the orchestrator merges them. Testing covers invariants only: parsers,
math, storage and safety rules, and layout math. Builders run clippy and the
tests of the crates they touch. Skip acceptance demos and per-widget
allocation suites. One review comes at the end (Z1).

| Batch | Builders |
|---|---|
| 1 | **A7+A8** widget API, desktop actions, transparent layers · **C1+C2** schema core, `rot config`, rot-ui config front end · **D1** packaging, catalog, lifecycle · **P1** rot-codec |
| 2 | **C3+C4** apps, Settings, shell, wm and rot.toml on the schema · **APP-Image** · **APP-Editor** · **APP-Media** |
| 3 | **APP-Reader** · **APP-Calculate** · **APP-Calendar** · **PAR-Explorer** |
| 4 | **APP-Secrets** · **APP-Fonts + APP-Color** · **PAR-System** (Settings, Monitor, Software, Launch) · **PAR-Desktop** (rot-wm, rot-shell) |
| 5 | **Z1** comment sweep and CI checks (A5/A6), dependency audit (D0), final review |

**Parity packages (PAR-\*).** Every app matches the best of XFCE, GNOME,
KDE, MATE and Openbox for its role: Thunar, Nautilus and Dolphin for
Explorer; GNOME Settings, KDE System Settings and xfce4-settings for
Settings; and so on. The builder first writes the parity gap list into the
app's plan file, ordered by daily use, then implements every item.
PAR-Desktop covers window-manager parity with Openbox and KWin (rules,
per-app settings, keyboard-driven everything, multi-monitor workflows) and
panel parity with xfce4-panel and Plasma (plugins as built-in modules,
per-output layout).

## A. Clean-code enforcement

### A1: process boundary (phase 1, lane A)

**Files:**
- `crates/rot-sys/src/process.rs`
- `crates/rot-desktop/src/{audio.rs,abus.rs,notify.rs,secrets.rs}`
- `apps/rot-monitor/src/journal.rs`
- `apps/rot-wm/src/spawn.rs`
- `apps/rot/src/pkg.rs`
- `apps/rot-settings/src/backends/{bluez.rs,power.rs,users.rs}` (tests only)
- `apps/rot-shell/src/tray.rs` (tests only)
- `crates/rot-ui/src/waker.rs` (doc example)

**Change:**
1. `Cmd::spawn_lines(&self, cancel) -> Result<Lines>`:
   - `Lines` owns the child and a `BufReader<ChildStdout>`;
   - `Lines::next_line()` is blocking;
   - `Lines::stdout_fd()` lets async callers wrap it in
     `async_io::Async`;
   - `Drop` sends SIGTERM to the child, waits a bounded time, then
     SIGKILL and reaps.
   The same rules as `stream`: absolute path, argv, stdin from secret or
   bytes.
2. `Cmd::detach(&self) -> Result<u32>`: double fork, own session,
   default signal dispositions, empty mask, stdio on /dev/null, the
   Cmd's env and cwd. `spawn_detached(argv, cwd)` becomes
   `Cmd::path(..).args(..).detach()` at its callers and is deleted.
3. Callers:
   - `rot_desktop::audio::subscribe` uses `spawn_lines`; delete the
     "Exception to the Cmd rule" paragraph;
   - `journal.rs` (journalctl follow) uses `spawn_lines`. Its 60 ms
     flood throttle becomes `Waker::send_latest`: the reader sends at
     most one pending wake and the UI drains.
   - `rot-wm/src/spawn.rs` builds a `Cmd` (resolved path, env from
     `expand_arg`) and calls `detach`. Delete its own `pre_exec` and
     `CommandExt` code.
   - `apps/rot/src/pkg.rs` uses `Cmd::run_attached`.
4. One private bus for D-Bus tests: `rot_desktop::abus::PrivateBus`
   (`start() -> Option<PrivateBus>`, `address()`, kills on drop), built
   on `Cmd::tool("dbus-daemon").spawn_lines`. Delete the six copies of
   `private_bus()` in rot-desktop (`abus`, `notify`, `secrets`),
   rot-settings (`bluez`, `power`, `users`) and rot-shell (`tray`).
5. The `waker.rs` doc example uses `Cmd`.

**Acceptance:**
- `rg -n 'Command::new|process::Command' crates apps --glob '*.rs'`
  matches only `crates/rot-sys/src/process.rs`.
- `rg -n 'fn private_bus' crates apps` finds nothing.
- Tests for `spawn_lines`:
  - lines arrive in order;
  - dropping kills and reaps the child (no zombie: `waitpid` returns
    ECHILD);
  - cancel works.
- Tests for `detach`: the pid is not our child, and the env and cwd
  apply (the child writes them to a temp file).
- `cargo test -p rot-sys -p rot-desktop -p rot-monitor -p rot-wm -p rot -p rot-settings -p rot-shell`

**Rules:** R. Add no new `#[allow]`.

### A2: OS boundary and directories (phase 1, lane B)

**Files:**
- rot-sys: `crates/rot-sys/src/{lib.rs,user.rs,signal.rs,ipc.rs,inotify.rs,locale.rs,sysconf.rs,fsutil.rs,mounts.rs}` (new modules as needed)
- rot-core: `crates/rot-core/src/{watch.rs,locale.rs,fmt.rs}`
- rot-storage: `crates/rot-storage/src/{inspect.rs,verify.rs}`
- rot-desktop: `crates/rot-desktop/src/{mime.rs,trash.rs,entry.rs,thumbs.rs,icons.rs}`
- rot-ui: `crates/rot-ui/src/{report.rs,file_dialog.rs}`
- rot-explorer: `apps/rot-explorer/src/{ops.rs,props.rs,watch.rs,app.rs,mounts.rs}`
- rot-monitor: `apps/rot-monitor/src/proc.rs`
- rot-clock: `apps/rot-clock/src/state.rs`
- `apps/rot-shell/src/ipc.rs`, `apps/rot-wm/src/ipc.rs`
- `apps/rot/src/{main.rs,backup.rs}`, `apps/rot-install/src/main.rs`
- every `Cargo.toml` that lists `libc`

**Change:**
1. Move every `libc` call outside rot-sys, rot-base and rot-wm's DRM/EGL
   into one rot-sys function each. Only the safe API is public.
   - `user::{uid, user_name(uid), group_name(gid)}` (`getpwuid_r`, `getgrgid_r`);
   - `signal::send(pid, Signal)` (pidfd);
   - `ipc::peer_uid(&UnixStream)` (SO_PEERCRED; used by rot-wm and
     rot-shell, whose two copies are deleted);
   - `inotify` (raw fd plus event parsing);
   - `locale::{langinfo, strftime_l}` behind rot_core::locale;
   - `sysconf::{clock_ticks, page_size}`;
   - `fsutil::exchange(a, b)` (renameat2 RENAME_EXCHANGE, `Unsupported`
     on ENOSYS/EINVAL);
   - `fsutil::{open_nofollow, is_sticky_dir}`;
   - `term` for rot-install and rot (tcgetattr and winsize).
   Error numbers that callers branch on become `std::io::ErrorKind`, or a
   rot-sys error enum.
2. `rot_core::watch` gains `MountWatch` (poll POLLPRI on
   `/proc/self/mountinfo`, batched through the existing `Batcher`).
   Explorer's mount thread is replaced by it, together with its 300 ms
   sleep. Explorer's own wake pipe and `poll` in `watch.rs` are replaced
   by `rot_core::watch`'s wake.
3. `crates/rot-ui/src/report.rs` uses `Instant` (no `clock_gettime`).
4. Directories:
   - add `fsutil::{home, xdg_data_home, xdg_cache_home, xdg_runtime_dir}`;
   - delete the private lookups in `rot-ui/file_dialog.rs`,
     `rot-explorer/app.rs` (`dir("XDG_CONFIG_HOME", ..)`),
     `rot-desktop/{entry,thumbs,icons}.rs` and `apps/rot/src/backup.rs`.
   `rot-wm/spawn.rs`'s `${VAR}` expansion of the session environment
   stays (it expands the environment of the child, not ours).
5. `[workspace.lints.rust] unsafe_code = "deny"`. Add
   `#![allow(unsafe_code)]` only at the crate roots of rot-sys and
   rot-base, and on the rot-wm modules that call DRM/EGL/udev. Remove
   `libc` from every other `Cargo.toml`.

**Acceptance:**
- `rg -n 'libc::' crates apps --glob '*.rs' | rg -v 'crates/rot-sys|crates/rot-base|apps/rot-wm'`
  finds nothing outside tests.
- `rg -n '"(HOME|XDG_[A-Z_]+)"' crates apps --glob '*.rs' | rg -v 'crates/rot-sys|rot-wm/src/spawn.rs'`
  finds nothing outside tests.
- `cargo machete` is clean.
- Unit tests:
  - `peer_uid` on a socketpair;
  - `user_name(uid())`;
  - `exchange` on tmpfs;
  - `MountWatch` fires on a bind mount when run as root, and is skipped
    otherwise.
- `cargo test` for every crate touched.

**Rules:** R. A1 owns `process.rs`; do not edit it.

### A3 / A4: lints (phase 2; A3 = `crates/**`, A4 = `apps/**`)

Both lanes start with the same first commit, which applies the
`clippy.toml` below verbatim. Identical edits merge cleanly. Lane A3
also owns the root `Cargo.toml`.

```toml
allow-unwrap-in-tests = true
allow-expect-in-tests = true
allow-panic-in-tests = true
allow-indexing-slicing-in-tests = true

disallowed-methods = [
  { path = "std::process::Command::new", reason = "spawn through rot_sys::process::Cmd" },
  { path = "std::thread::sleep", reason = "wait with Waker::send_after, Cx::set_timer, CancelToken::wait_timeout or rot_core::watch::Batcher" },
  { path = "std::fs::write", reason = "write with rot_sys::fsutil::atomic_write" },
  { path = "std::fs::read_to_string", reason = "read with rot_sys::fsutil::read_opt / read_capped (bounded)" },
  { path = "std::fs::read", reason = "read with rot_sys::fsutil::read_bytes_capped (bounded)" },
  { path = "std::env::home_dir", reason = "rot_sys::fsutil::home" },
  { path = "std::time::SystemTime::now", reason = "wall-clock time is rot_core::locale::now() (jiff)" },
  { path = "f32::round", reason = "pixels: rot_base::px/snap/line_px; value steps: rot_base::round_step" },
  { path = "f64::round", reason = "pixels: rot_base::px/snap/line_px; value steps: rot_base::round_step" },
  { path = "libc::time", reason = "jiff via rot_core::locale", allow-invalid = true },
  { path = "libc::localtime_r", reason = "jiff via rot_core::locale", allow-invalid = true },
  { path = "libc::gmtime_r", reason = "jiff via rot_core::locale", allow-invalid = true },
  { path = "libc::mktime", reason = "jiff via rot_core::locale", allow-invalid = true },
  { path = "libc::strftime", reason = "rot_core::locale::strftime", allow-invalid = true },
  { path = "libc::tzset", reason = "jiff via rot_core::locale", allow-invalid = true },
  { path = "libc::clock_gettime", reason = "std::time::Instant", allow-invalid = true },
]
disallowed-types = [
  { path = "std::process::Command", reason = "rot_sys::process::Cmd" },
  { path = "chrono::DateTime", reason = "jiff via rot_core::locale", allow-invalid = true },
  { path = "chrono::NaiveDateTime", reason = "jiff via rot_core::locale", allow-invalid = true },
  { path = "chrono::NaiveDate", reason = "rot_core::locale::CivilDate", allow-invalid = true },
]
```

**Change, both lanes, in their own tree:**
1. Fix every violation the new config reports, on the canonical path from
   §1.
   - Tests use `atomic_write` and `read_capped` too (clippy does not
     exempt tests from `disallowed_methods`).
   - Rounding:
     - logical to physical becomes `rot_base::px` (or `px(..) as f32`
       where a float position is needed);
     - value steps (`SpinBox`, `Slider::snap_to_step`, the duplicate in
       `spinbox.rs:44`) become one `rot_base::round_step(v, step)`;
     - ratios of `control_h` (`checkbox.rs:51`, `menu.rs:579`,
       `date_grid.rs:330-337`, `color_picker.rs:186`, `theme.rs:89-90`)
       become `Metrics` fields or reuse `metrics.mark`/`bar_h`;
     - the rot-theme colour-channel conversions (`(c * 255.0).round()`)
       go through one `rot_theme::Rgba::quantize` function. That
       function is the one place with
       `#[expect(clippy::disallowed_methods, reason = "8-bit colour quantization")]`.
   - Sleeps:
     - `rot-sys/cancel.rs` waits on its condvar with
       `wait_timeout` instead of sleeping in a thread;
     - `rot-clock/ring.rs` waits on the notification or the timeout
       through the bus future's timeout;
     - `rot-clock/state.rs` takes the lock with a bounded blocking
       `flock`, through `rot_sys::lock`;
     - `rot-ui/image.rs` and `env_tests.rs` tests wait on a channel
       with `recv_timeout`.
   - Allowed `#[expect(clippy::disallowed_methods, reason = ..)]`: only
     `rot-sys` `process.rs`, `fsutil.rs` and `locale.rs` (the
     implementations themselves), and `rot_theme::Rgba::quantize`.
2. A3 adds `rot_base::round_step` and `fsutil::read_bytes_capped`, so
   A4 depends on them. Order inside the phase: A3's first commit adds
   both functions plus clippy.toml. A4 rebases onto that commit before
   starting.

**Acceptance:**
- `cargo clippy --workspace --all-targets -- -D warnings` passes.
- The clippy output has no "does not refer to an existing" warning for
  the non-`allow-invalid` paths.
- `rg -n 'expect\(clippy::disallowed' crates apps` lists only the
  allowed places above.
- In the report, show one deliberately added violation per rule being
  rejected (then removed).

**Rules:** R.

### A5 / A6: comment sweep and CI checks (phase 3; A5 = `crates/**`, A6 = `apps/**`, `ci/**`, `arch/**`, `.github/**`)

**Change:**
1. Read every comment and doc comment in your tree. Rewrite or delete
   each one that:
   - gives history ("was", "now", "no longer", "used to", "replaces",
     "the old …", "moved from");
   - names a plan, package, checkpoint or invariant id (`C8`, `G15`,
     `S8`, `WP4`, `I7`, "core plan", "Gap checkpoint B", `§2`);
   - describes intent that the code does not implement.
   What a comment keeps: what the code does and why, now.
   Examples:
   - `crates/rot-ui/src/lib.rs:130`;
   - `frame_tests.rs:2`;
   - `wayland/mod.rs:513`;
   - `gap_tests.rs:219`;
   - `tests/alloc.rs:1`;
   - `ui/frame.rs:14`;
   - `wayland/sched.rs:1-6`;
   - `color_picker.rs:9`;
   - the "0 → 1: files without a `schema` key" style notes in app
     `config.rs` files.
   Test names follow the same rule.
2. A6 adds `ci/rot-dev.py check-comments` (typed, `mypy --strict`,
   stdlib).
   - It scans tracked `*.rs *.py *.toml *.sh *.yml *.service *.timer PKGBUILD`
     files and skips `target`, `.git` and `.claude`.
   - Comment text is:
     - Rust: everything after `//` that is not part of `://`, on a
       line whose `//` is not inside a string literal (count `"` before
       it, ignoring `\"`);
     - Python, TOML, shell and YAML: everything after a `#` that starts
       the line or follows whitespace.
   - Patterns:
     - `\bC\d{1,2}\b`
     - `\bWP\d+\b`
     - `\((?:[GSI]\d{1,2})[,)]`
     - `\b[GSC]\d{1,2}:`
     - `\binvariant I\d+\b`
     - `\bcore plan\b`
     - `[Cc]heckpoint [A-E]\b`
     - `§\s?\d`
     - `docs/plans/`
     - `\b(ux-cohesion|rot-ui-gaps|wave ?\d)\b`
     - `\b(no longer|used to|previously|formerly|is gone|was replaced|were removed)\b`
   - Output is `path:line: pattern: text`, and the exit code follows
     the CLI convention.
   - Unit tests in the same file, run by `python3 -I ci/rot-dev.py
     self-test`: string literals with `%C3`, URLs, and a real hit.
3. A6 adds `ci/rot-dev.py check-canon`. It fails when:
   - a `Cargo.toml` outside rot-sys, rot-base and rot-wm lists `libc`;
   - any `Cargo.toml` lists `chrono`, `time`, `nix`, `dirs`,
     `directories`, `notify` or `tokio` as a direct dependency;
   - `"HOME"` or `"XDG_..."` string literals appear in `.rs` outside
     `crates/rot-sys` and `apps/rot-wm/src/spawn.rs`;
   - a tracked `.py` or `.sh` file exists outside `ci/` (PKGBUILDs and
     `.install` files are bash by makepkg's definition and are not
     `.sh`).
4. A6 wires `check-comments`, `check-canon` and `self-test` into
   `.github/workflows/ci.yml`, next to `check-gaps`.
5. Any file referenced nowhere is deleted (git keeps it),
   unless the owner decides otherwise (see the report).
   `rot-icon-overlay.py` breaks the "tooling is `ci/rot-dev.py`" rule
   either way.

**Acceptance:**
- `python3 -I ci/rot-dev.py check-comments`, `check-canon`, `check-gaps`
  and `self-test` pass on the merged tree.
- `pipx run mypy --strict ci/*.py` passes.
- `rg -n '// .*\b(core plan|WP\d|checkpoint [A-E])' crates apps` finds
  nothing.

**Rules:** R. Behaviour does not change. If a comment reveals a bug, report
it; do not fix it here.

### A7: rot-ui widget API review (phase 4, lane A)

**Files:**
- `crates/rot-ui/src/widgets/**`, `crates/rot-ui/src/textarea/**`, `crates/rot-ui/src/ui/tree.rs`
- the `ui.get_mut(` sites in:
  - `apps/rot-clock/src/pages/*.rs`
  - `apps/rot-explorer/src/app.rs`
  - `apps/rot-monitor/src/{app.rs,proc.rs}`
  - `apps/rot-settings/src/**`
  - `apps/rot-software/src/app.rs`
- excluded: rot-launch and rot-shell, which belong to A8

**Change:**
1. **Every setter reports change.**
   - Each `pub fn set_*`, `select*`, `clear*`, `toggle`, `insert`,
     `remove`, `scroll_to*` and `set_roots`/`set_children` on a widget
     returns `bool` (changed) or `Change` (`Paint` when only pixels
     change).
   - Known offenders:
     - `ScrollBar::{set_range,set_line,set_offset}`;
     - `Canvas::set_offset`;
     - `Tabs::{insert,remove}`;
     - `Tree::{set_roots,set_children}`;
     - `TextArea::{set_text,select,scroll_to,set_highlighter,set_marks,set_annotations}`;
     - `TextInput::select`;
     - `IconGrid::select_keys`;
     - `Table::{clear,set_single,toggle,set_cursor,set_column_width,select_keys,select_row,clear_selection,scroll_to_row,set_scroll_y}`;
     - `ImageView::{set_image,set_fit,set_crop}`;
     - `Menu::{set_enabled,select_first}`;
     - `MenuBar::set_enabled`.
   - Find the rest with
     `rg -n 'pub fn (set_|select|clear|toggle|insert|remove|scroll_to)' crates/rot-ui/src`.
2. **`update` is the one path.**
   - Every app call `ui.get_mut(id)` that mutates a widget becomes
     `ui.update(id, |w| w.set_…(…))`.
   - `get_mut` stays for multi-step edits, documented as "always
     relayouts".
   - `get_mut_quiet` + `damage_bounds` stays only in Monitor's row damage.
3. **Metric leftovers.**
   - Delete the `control_h * k` copies that A3 did not reach. Run
     ux-cohesion's audit greps (§A "Token gaps") over rot-ui and fix every
     remaining literal size.
   - Record each ux-cohesion WP4–WP6 acceptance line that still fails, and
     fix it if it is in your files.
4. A headless test per changed widget: a setter called twice with the
   same value returns false, and `Ui::update` then leaves no damage.

**Acceptance:**
- `rg -n 'pub fn (set_|select|clear_|toggle|scroll_to)[a-z_]*\(&mut self[^)]*\)\s*\{' crates/rot-ui/src`
  finds nothing.
- `rg -n 'ui\.get_mut\(' apps` lists only multi-step edits, each with a
  one-line reason in the report.
- `cargo test -p rot-ui` and the apps touched.

**Rules:** R.

**A7 addendum:** `rot_desktop::abus::PrivateBus` exists only for tests, yet it is public and always compiled. Put it behind a `test-support` feature that the dependent crates enable in `[dev-dependencies]`, so test scaffolding stays out of the shipped API. Check every crate for other test-only public items and treat them the same way.

### A8: desktop actions, transparent layer surfaces, the core in ARCHITECTURE (phase 4, lane B)

**Files:**
- `crates/rot-desktop/src/{entry.rs,launch.rs}`, `apps/rot-launch/**`
- `crates/rot-ui/src/wayland/{spec.rs,win.rs,surface.rs}`, `crates/rot-ui/src/ui/paint.rs`
- `apps/rot-shell/**`
- `docs/ARCHITECTURE.md`, `docs/plans/{core.md,rot-ui-gaps.md,ux-cohesion.md}`

**Change:**
1. **`[Desktop Action]`.**
   - `Entry` gains `actions: Vec<Action { id, name, icon, exec }>`. These
     are parsed from `Actions=` and `[Desktop Action <id>]` groups, with
     localized `Name` and the same field-code expansion as `Exec`.
   - `launch::launch_action(entry, id, files)`.
   - rot-launch:
     - a result row with actions shows them as child rows (Right/Left
       expands and collapses; Enter launches; actions also match on
       their own names, ranked below the entry);
     - `--dmenu` does not show them.
   - Closes gap `launch-actions` (delete the marker and the row).
   - Tests on fixtures: Firefox-style `new-window;new-private-window;`,
     a missing group (skipped with a log line) and localized names.
2. **Transparent layer surfaces.**
   - `LayerSpec` gains `opaque: bool` (default true).
   - When it is false:
     - the buffer is Argb8888 premultiplied;
     - damage rects are cleared to transparent before painting;
     - the root container paints no background;
     - no `wl_surface.set_opaque_region` is set (opaque surfaces keep
       their region).
   - rot-shell's notification stack opens with `opaque: false`. Cards
     paint their own surface, so the gaps between cards show what is
     below.
   - Exact-pixel headless test: a gap pixel is (0,0,0,0), a card pixel
     is the `surface` token.
   - The bar stays opaque.
3. **rot-shell `get_mut` sites** follow A7's rule (`update`).
4. **ARCHITECTURE.md, current state only.**
   - *Native platform*: write the core summary, which was never written.
     It covers:
     - `Env` (one per thread: TextSystem, image store, caches);
     - layout on taffy (min/max-content, constraint caching,
       baselines, `grid_cols`);
     - the cache table with keys and bounds (all `rot_base::Lru`);
     - the frame pipeline (damage, one-pass paint order, scroll blit,
       incremental access tree);
     - the frame clock (timers, `Tween`, idle = no wakeups);
     - pointer routing (`PointerArea`, bubbling);
     - the sizing vocabulary (`Metrics`, `DialogWidth`, `ColumnWidth`);
     - the budgets and how each is checked (`ROT_UI_STATS`, the
       allocation test).
     Delete the stale parts of *As built (first slice)* that it supersedes.
   - *Conventions*: add the canonical-path table from §1 of this plan as
     the rule.
   - *Tooling*: list `check-comments`, `check-canon` and `self-test`.
   - *Status*:
     - merge the duplicate `rot-software` rows;
     - turn "was N" or "found and fixed" phrasing into the current
       state;
     - keep test dates and what each test covered.
   - *Audit ledger*: rot-ui and the apps get "2026-12 wave 2 static review".
   - *Next*: point to `docs/plans/wave2.md` only.
5. Completed plans: delete `docs/plans/core.md` and
   `docs/plans/rot-ui-gaps.md`. Their results are in ARCHITECTURE. Also
   delete `docs/plans/ux-cohesion.md`: A7 reports its leftovers, and
   they are added to Z1's list in this file. DESIGN.md's "(to add)"
   markers that A3/A7 implemented are updated; the others point to wave2
   §A7.

**Acceptance:**
- `cargo test -p rot-desktop -p rot-launch -p rot-ui -p rot-shell`
- `ci/rot-dev.py check-gaps`
- `rg -n 'ux-cohesion|rot-ui-gaps|core\.md' docs` matches only this file.

**Rules:** R.

---

## C. Customization surface

**Target:**
- Every component has one schema file. It is the single source for:
  - keys, types, defaults, ranges, choices;
  - labels and help;
  - groups;
  - commands and their default chords.
- One loader validates each key on its own: a bad key falls back to its
  default, the other keys still apply, and the problem is reported as
  `file: key: message`.
- One CLI (`rot config`) works for every component.
- Every app generates its Preferences dialog from the schema.
- Settings indexes every schema for search and opens the owning place.
  No setting has two homes.
- The watcher reads the file off the UI thread and the app reloads live.
- Keymaps: `[keys]` maps a command to a chord, and the commands come from
  the schema.
- The compositor keeps `[bindings]` (chord → action), described by the
  same schema format.

**Schema file** `data/<component>.schema.toml`, installed to
`/usr/share/rot/schema/<component>.schema.toml`:

```toml
component = "clock"            # file stem of ~/.config/rot/clock.toml
schema = 1                     # current file schema version
title = "Clock"
app = "rot-clock"              # binary that owns the settings (Preferences: `rot-clock --preferences [KEY]`); absent = Rot Settings owns them
include = ["standard"]         # standard commands (quit, close, preferences, help, find, refresh, …)

[[group]]
id = "clock"
title = "Clock"

[[key]]
path = "clock.format"          # TOML path; tables are implied by the paths
group = "clock"
type = "choice"                # bool | int | float | string | choice | path | color | font | chord | list | map | records
choices = [["locale", "As the language says"], ["24h", "24-hour"], ["12h", "12-hour"]]
default = "locale"
label = "Time format"
help = "How times are written in every view."

[[key]]
path = "clock.ring_minutes"
group = "clock"
type = "int"
min = 1
max = 60
unit = "min"
default = 5
label = "Ring for"

[[command]]
name = "page.world"
chord = "Ctrl+1"
scope = "global"               # global | focused
label = "World"
menu = "View"                  # menu that shows it with its accelerator (optional)
```

**Types:**
- `path` takes `kind = file|dir` and `mime = [...]`.
- `color` is `#rrggbb` or a token role.
- `font` is a family name from rot-text enumeration.
- `chord` is `Shortcuts::parse`.
- `list` takes `item = { type = … }`.
- `map` takes `key_type` and `value = { … }`.
- `records` is an array of tables with `fields = [[key]…]`.

A `records` value is valid or invalid as a whole record: one bad field
drops that record and reports it. `[keys]` is implicit: a `map` from
command names (this schema's commands plus the included ones) to chord
lists (`"Ctrl+N|Ctrl+T"`, `""` = unbound).

### C1: schema core and `rot config` (phase 5, lane A)

**Files:**
- `crates/rot-core/src/{schema.rs (new),config.rs,lib.rs}`
- `crates/rot-core/data/standard.schema.toml` (new)
- `apps/rot/src/sys.rs`
- `docs/ARCHITECTURE.md` (Configuration section)

**Change:**
1. `rot_core::schema`:
   - `Schema::parse(&str) -> Result<Schema, Invalid>`, with include
     resolution against compiled-in includes (`standard`);
   - `defaults() -> Table`;
   - `check(&Table) -> (Table, Vec<Diagnostic>)` returns the valid
     subset, with defaults filled in for invalid or missing keys;
   - `commands()`, `key(path)`, `groups()`;
   - `render_documented() -> String`: the commented defaults file, with
     help as comments and ranges and choices listed;
   - `registry() -> Vec<Schema>`: every installed
     `/usr/share/rot/schema/*.schema.toml` plus compiled-in ones;
     `ROT_DATA_DIR` overrides the base directory, as `catalog` does.
2. `config::load_component` becomes
   `load_component::<T>(schema: &Schema, migrations) -> Loaded<T> { value, problems }`.
   It:
   - parses the layers;
   - migrates in memory (a file is never rewritten by loading);
   - checks each key;
   - merges;
   - deserializes `T`, which needs no hand-written `Default`.
   Loading never fails: an unreadable layer is reported and skipped.
   A schema newer than the binary skips that layer with the existing
   message and leaves the file untouched.
   `component_from_layers` stays as the pure core for tests.
3. `set_key`/`unset_key` validate the one key against the schema, then
   the whole resulting file. They write with `atomic_write` and keep
   comments, using `toml_edit` if comments are lost today; check this
   and decide in the report.
4. `rot config`:
   - `[--component NAME] path | get [KEY] | set KEY VALUE [--system] | reset KEY [--system] | check | defaults [--schema FILE] | list`;
   - `defaults --schema FILE` renders the documented defaults of a
     schema file that is not installed (used by `build()` in the
     PKGBUILD);
   - `list` prints the registry;
   - `check` checks every component;
   - default component is `rot`;
   - `--json` everywhere;
   - errors follow DESIGN §15.
5. Tests:
   - schema parse errors with line numbers;
   - every type's validation, accepted and refused;
   - per-key fallback;
   - one bad record dropped;
   - unknown key reported and dropped;
   - newer schema skipped;
   - include of the standard commands;
   - a chord that collides inside one scope reported;
   - `render_documented` round-trips through `check` with no problems.

**Acceptance:**
- `cargo test -p rot-core -p rot`
- `rot config --component clock check` works against a temp
  `ROT_DATA_DIR`. Apps migrate in C3/C4, so for now the registry holds
  only `standard` and a test schema.

**Rules:** R.

### C2: rot-ui configuration front end (phase 6, lane A)

**Files:**
- `crates/rot-ui/src/{standard.rs,watch.rs,lib.rs}`
- `crates/rot-ui/src/wayland/{mod.rs,app.rs}`
- `crates/rot-ui/src/widgets/{key_capture.rs (new),mod.rs}`
- `crates/rot-ui/src/prefs.rs` (new)

**Change (all additive: apps switch in C3/C4):**
1. **Configuration I/O off the UI thread** (closes gap `ui-config-io`
   for rot-ui):
   - `standard::Config::<T>::start(schema, migrations)` spawns the
     layer read on a thread at the start of `main`;
   - `run`/`run_multi` join it before `App::build`, so the read overlaps
     the Wayland connection, font enumeration and token load;
   - the watcher thread reads the changed layers (bounded) and delivers
     `ConfigText` to `App::config_changed(ui, name, text)`; the UI
     thread only parses (pure).
2. **Commands from the schema**:
   - `bind_commands(ui, &schema, &cfg.keys) -> Vec<Diagnostic>` replaces
     `bind_keys` + `KeyDef` + `STANDARD_KEYS`; delete those once C3/C4
     have switched (C4's last commit);
   - `standard_menu_bar` takes accelerator text from the bound chords.
3. **`KeyCapture` widget**: shows a chord, captures the next chord on
   activation (Esc cancels, Backspace clears), reports conflicts through
   `Shortcuts`, and is exact-pixel tested. Closes the key-capture part of
   gap `ui-inputs`.
4. **`prefs::preferences_dialog(schema, cfg_file, focus: Option<&str>) -> DialogSpec`.**
   It is a modeless dialog with:
   - one `SidebarStack` page per schema group plus a *Shortcuts* page,
     a two-column `grid_cols([Px(form_label_w), Fr(1)])` form;
   - controls:
     - `bool` → `Switch`;
     - `int`/`float` → `SpinBox` with unit;
     - `choice` → `ComboBox`;
     - `string` → `TextInput`;
     - `path` → `TextInput` + `FileDialog` button;
     - `color` → `ColorButton`;
     - `font` → `ComboBox` over rot-text families with search;
     - `chord` → `KeyCapture`;
     - `list`/`map`/`records` → a `Table` with Add/Remove/Edit;
   - each control writes its one key through `config::set_key` (typed
     values debounced 300 ms) and "Reset" calls `unset_key`;
   - the file watcher then reloads like any external edit (one path);
   - help text is a `Label` (Caption, muted) under the control;
   - `focus` scrolls to the key and focuses it.
   Standard argv `--preferences [KEY]` (parsed by `standard::argv`)
   opens it at start.
5. Tests:
   - headless dialog build from a test schema (one control per type);
   - writing a value calls `set_key` on a temp file;
   - `KeyCapture` state machine;
   - config text delivered by a real inotify event in a temp dir.

**Acceptance:** `cargo test -p rot-ui`; existing apps still build unchanged.

**Rules:** R.

### C3: apps on the schema (phase 7, lane A)

**Files:** `apps/rot-{clock,explorer,monitor,software,launch}/**` (config,
data, main, app, preferences code), and their `package_*` blocks in
`arch/pkgbuilds/rot/PKGBUILD`.

**Change per app:**
1. Write `data/<app>.schema.toml`. Every key in today's config structs
   and `data/<app>.toml` gets a type, range or choices, label, help and
   group. Every `KeyDef` becomes a `[[command]]`.
2. Delete:
   - `data/<app>.toml` (the PKGBUILD renders it from the schema, see
     item 6);
   - the hand range/choice checks in `validate()` (only cross-key
     semantics stay);
   - the `Default` impls;
   - `KEYS`;
   - the "shipped == default" tests, which the schema tests replace.
3. `main.rs`: `Config::start` first. `config_changed` uses `ConfigText`.
   Problems go to the `StatusBar` as `file: key: message`
   (`Tone::Urgent`).
4. Preferences: hand-built preference dialogs are deleted and replaced
   by `preferences_dialog`. Clock's preference dialog moves to the
   schema, and its `WakeSystem=` probe becomes a validation hook
   (`schema` `check` callback for `clock.wake_system`).
5. rot-launch:
   - it gains `[keys]` through the schema (it had none);
   - its config is read once (short-lived process);
   - a `--preferences` run opens the dialog as a normal toplevel.
6. PKGBUILD:
   - `build()` renders `target/defaults/<app>.toml` with
     `target/release/rot config defaults --schema apps/<app>/data/<app>.schema.toml`;
   - `_rot_ui_app` installs the schema to `/usr/share/rot/schema/` and
     the rendered defaults to `/usr/share/rot/`. C3 makes this
     function change; C4 only adds its own components' lines.

**Acceptance:**
- `cargo test` for the five apps.
- `rot config --component <app> check` passes against
  `ROT_DATA_DIR=<tree>`.
- `rg -n 'KeyDef|fn validate' apps/rot-{clock,explorer,monitor,software,launch}`
  shows only cross-key checks.

**Rules:** R.

### C4: Settings, shell, wm and rot.toml on the schema (phase 7, lane B)

**Files:**
- `apps/rot-settings/**`, `apps/rot-shell/**`
- `apps/rot-wm/src/config.rs`, `apps/rot-wm/data/**`
- `crates/rot-core/src/config.rs` (rot.toml `Config`)
- `crates/rot-core/data/rot.schema.toml` (new)
- `crates/rot-ui/src/standard.rs` (delete `KeyDef`/`bind_keys` in the last commit)
- the matching PKGBUILD `package_*` blocks
- `docs/ARCHITECTURE.md`

**Change:**
1. Schemas:
   - `rot.schema.toml`: `[appearance]` (choices from installed palettes
     through a `choices_from = "palettes"` hook resolved by
     `rot_core::appearance`), `[desktop]`, `[backup]`, keybindings;
   - `wm.schema.toml`: `[bindings]` as a `map` chord → action string,
     with actions validated by rot-wm's semantic check; `[[rule]]` and
     `[[output]]` as `records`;
   - `shell.schema.toml`;
   - `settings.schema.toml`.
   The rot-wm lib keeps only semantic validation (xkb keymaps, actions,
   layouts) on top of `Schema::check`.
2. **Settings pages take control, label, range and help from the schema
   by key path.** `model::Control` and the duplicated choice lists for
   schema keys are deleted. Live pages (`Op`) stay as they are.
3. **Settings search** indexes every schema in the registry:
   - a hit on a key owned by an app (`app = …`) shows "In <Title> ›
     Preferences";
   - Enter runs
     `rot_desktop::launch(["<app>", "--preferences", "<key>"])`;
   - a hit on `wm`, `shell` or `rot` opens the owning Settings page.
4. **Keyboard page binding editor**:
   - a `Table` of `[bindings]` (chord via `KeyCapture`, action
     `ComboBox` from rot-wm's action list, argument `TextInput`);
   - written through `set_key` + IPC `reload`;
   - closes gap `settings-binding-editor`.
5. rot-shell and rot-wm reload live through `rot_core::watch`.
   - rot-wm reports problems with `notify`. It sends one notification
     per reload that has problems, with the text `wm.toml: key: message`.
   - rot-shell shows the problem in its bar's status cell.
6. Last commit: delete `KeyDef`, `STANDARD_KEYS` and `bind_keys` from
   rot-ui (all callers are gone after C3 and C4 merge). C4 rebases on
   C3 before this commit.

**Acceptance:**
- `cargo test -p rot-settings -p rot-shell -p rot-wm -p rot-core -p rot-ui`
- `rot config check` (all components) passes on the tree.
- Settings search for `ring` lists Clock's key with the cross-link.
- `rg -n 'KeyDef|STANDARD_KEYS' crates apps` finds nothing.

**Rules:** R.

---

## D. Reliability of the distribution

### D1: packaging, catalog, lifecycle (phase 5, lane B)

**Files:**
- `arch/pkgbuilds/rot/PKGBUILD`, `arch/catalog.toml`, `arch/defaults/**`
- `crates/rot-install/src/layer.rs`, `crates/rot-core/src/catalog.rs`
- `ci/rot-dev.py`
- `apps/rot-clock/src/{units.rs,planner.rs}`: whichever files write the
  alarm units; see Change 5
- `apps/rot-clock/data/rot-alarm@.service` (new)
- `docs/ARCHITECTURE.md` (Packages)

**Change:**
1. **PKGBUILD:**
   - `build()` runs `cargo build --frozen --release --workspace --bins`;
   - `check()` runs `cargo test --frozen --release --workspace`. No
     hand-kept `-p` lists remain;
   - one bash function `_rot_ui_app <bin> <Name>` installs the binary,
     the `.desktop` file and `data/<name>.toml`. Every rot-ui app's
     `package_*` calls it after setting pkgdesc, depends and
     optdepends. C3 and C4 change the function so it installs the
     schema file and the defaults that `build()` renders with
     `rot config defaults --schema`, instead of `data/<name>.toml`;
   - the header comment lists every package.
2. **`rot-defaults`:**
   - delete the stale `fuzzel` and `waybar` configs (rot-launch and
     rot-shell replace them) and their optdepends;
   - add `arch/defaults/xdg/rot-mimeapps.list` with `inode/directory`
     → `org.rot.Explorer.desktop` (apps append their types when they
     land);
   - pkgdesc: "Rot session defaults (mimeapps, foot)".
3. **Catalog:**
   - every Rot package belongs to exactly one place: the `rot-cli`
     group, `[[desktop]] rot`, or `rot-apps`;
   - `rot-apps` keeps `rot-clock`;
   - `rot_core::catalog::rot_packages(&Catalog) -> Vec<String>` (every
     name from `rot = [...]` lists).
4. **Uninstall from data:**
   - `rot_install::layer` takes its package list from
     `catalog::rot_packages` (plus `rot-keyring`);
   - delete the hard-coded array and the test that compares it with
     the PKGBUILD;
   - `ci/rot-dev.py check-packaging` fails unless PKGBUILD `pkgname`
     == `rot_packages ∪ {rot-keyring}`, and unless every `package_rot-*`
     of a rot-ui app calls `_rot_ui_app`;
   - wire `check-packaging` into CI.
5. **Clock alarm units:**
   - ship `/usr/lib/systemd/user/rot-alarm@.service`
     (`ExecStart=/usr/bin/rot-clock --ring alarm %i`);
   - the planner writes only `rot-alarm-<id>.timer` with
     `Unit=rot-alarm@<id>.service`, and existing per-alarm `.service`
     files it owns are removed at reconcile;
   - removing the package then leaves only inert timers (their unit is
     gone), not services that exec a missing binary.
   - Timers stay transient `systemd-run` units, as today.
6. **ARCHITECTURE *Packages*:**
   - one table row per package;
   - a "Lifecycle" paragraph:
     - install = catalog resolve + pacstrap/pacman;
     - update = `pacman -Syu` only (no partial upgrades), with config
       migrations in memory and files rewritten only by a user write;
     - rollback = `rot snapshot rollback`, where an older binary skips
       a newer-schema file, says so and leaves it untouched;
     - uninstall = `rot uninstall` (catalog-driven) or
       `rot-install --uninstall` (receipt-driven);
     - user files Rot apps create are listed (`~/.config/rot/*`,
       `~/.local/state/rot/*`, `~/.config/systemd/user/rot-alarm-*.timer`)
       and are never removed by package removal.

**Acceptance:**
- `ci/rot-dev.py check-packaging`, `check-catalog --offline` (if it
  exists; otherwise the `rot catalog check` call from `check()`) and
  `check-gaps` pass.
- `cargo test -p rot-install -p rot-core -p rot-clock`
- `makepkg --printsrcinfo` parses.
- Run `ci/rot-dev.py packages` once at the end. If it fails, report it;
  do not loop.

**Rules:** R.

### V1: VM checklist (one later session, the owner runs it; ordered so each step leaves the state the next needs)

Record each result in ARCHITECTURE Status (date, what ran, result).
A failure becomes a Gaps row or a fix package. Do not fix during the
session.

1. Build:
   - `ci/rot-dev.py packages`
   - `ci/rot-dev.py repo`
   - `ci/rot-dev.py iso-vm`
2. **Install, UEFI, workstation profile, rot desktop, btrfs + LUKS2**,
   through the `rot-install` TUI on the VM console (QEMU sendkey).
   Check:
   - systemd-boot entries;
   - `pacman -Qq | grep '^rot-'` == `rot catalog resolve workstation`
     ∩ rot packages;
   - `rot doctor` clean.
3. **Install, BIOS/GRUB, minimal profile, ext4** (never run before).
   Check boot and `rot boot`.
4. First login: greetd → rot session. Check:
   - `XDG_CONFIG_DIRS` contains `/usr/share/rot/xdg`;
   - `xdg-mime query default inode/directory` = Explorer;
   - rot-shell autostarts;
   - notification gaps are transparent: `grim` pixel at a gap equals
     the wallpaper.
5. **`core-rss-figure`**: run each rot-ui app under a nested compositor
   at 1280x800, idle 60 s on its first page, quit with
   `ROT_UI_STATS=1`, and record `RssAnon` (budget ≤ 40 MiB).
6. **`ui-a11y-delta`**: Orca or accerciser on Monitor › Processes at
   1 s refresh. AT-SPI traffic must show row updates, not whole-tree
   re-sends.
7. rot-shell:
   - threads ≤ 5 in `/proc/<pid>/task`;
   - nm-applet tray menu;
   - fractional scale 1.25 via `wlr-randr`;
   - a second output hot-plugged (QEMU `device_add`).
8. Settings live pages:
   - Displays apply/revert/save;
   - Sound on a PipeWire null sink;
   - Network on user-mode NM;
   - Users (add, rename, admin, remove; polkit prompt);
   - Login (pkexec write; tuigreet shows the new default);
   - Keyboard binding editor (wm reload).
9. Software:
   - install, remove and `-Syu` through polkit with the log stream;
   - db.lck message;
   - pkexec cancelled;
   - paru in foot;
   - orphans;
   - news.
10. Explorer:
    - copy/move/Trash across btrfs ↔ tmpfs;
    - the conflict dialog;
    - USB hot-plug refreshes the sidebar (`MountWatch`);
    - image thumbnails.
11. Clock:
    - an alarm rings with the window closed (`rot-alarm@` template);
    - snooze;
    - a timer survives a reboot;
    - the `WakeSystem=` probe.
12. Launcher: Firefox "New Private Window" action.
13. **Customization**, for each app:
    - an external edit with one bad key keeps the other keys and shows
      `file: key: message`;
    - `rot config --component clock set clock.seconds true` applies
      live;
    - Settings search → `--preferences` opens at the key;
    - a rebinding in Preferences › Shortcuts works at once.
14. **Update path**: bump `pkgrel`, run `repo`, then `pacman -Syu` in
    the running session. Running apps keep working; restarted apps run
    the new version; no `.pacnew` for Rot files.
15. **Rollback**:
    - `rot snapshot create`;
    - upgrade (14);
    - write a config through Settings;
    - `rot snapshot rollback N`, reboot.
    Expect:
    - older packages;
    - a newer-schema file is skipped with the message and left
      unchanged;
    - `@rot-before-rollback-*` exists.
16. systemd-boot `rot boot set-default` / `set-timeout`; keyring
    `--init` path.
17. **Uninstall the layer**: `rot uninstall`, then reboot. Expect:
    - a conventional Arch boots;
    - no `rot-*` packages;
    - greetd falls back;
    - pacman.conf has no `[rot]`;
    - `pacreport --unowned-files` shows nothing Rot left in `/usr`;
    - `rot-alarm-*.timer` files are inert (`systemctl --user list-timers`
      shows them failed to load, not executing).
18. **Uninstall the installation** from the live medium:
    `rot-install --uninstall` on the LUKS install. The receipt-named
    partitions are gone and the neighbouring partition on the same disk
    is untouched (compare `sfdisk --dump` before and after).

---

## B. Applications

Every app follows `docs/plans/README.md` (shared skeleton, revised for
the core and the schema) and its own plan, which is revised against the
real API. Each app is one package with the plan's commits as
checkpoints. Packaging, catalog and mimeapps changes are part of the
app's last commit. They use `_rot_ui_app` and append to `rot-apps` and
`rot-mimeapps.list`.

### P1: rot-codec, one image codec (phase 6, lane B)

**Files:**
- `crates/rot-codec/**` (new)
- `crates/rot-ui/src/image.rs`, `crates/rot-ui/Cargo.toml`
- `crates/rot-desktop/src/thumbs.rs`, `crates/rot-desktop/Cargo.toml`
- `apps/rot-explorer/src/{thumbs.rs (new),model.rs,app.rs}` (thumbnails only)
- root `Cargo.toml` (workspace member and dependency entry)
- `docs/ARCHITECTURE.md` (Workspace row, Gaps)

**Change:**
1. `rot-codec`:
   - `decode(bytes | path, max_pixels) -> Decoded { frames: Vec<Frame { rgba, w, h, delay }>, icc, exif_orientation }`;
   - `encode(format, rgba, w, h, opts)`: PNG with text chunks always;
     JPEG (quality), WebP and the other `image` encoders behind `photo`;
   - `orient(&mut Frame, o)`;
   - `to_srgb(&mut Frame, icc)`;
   - `exif_fields(bytes) -> Vec<(tag, value)>`, the one EXIF reader;
   - `thumbnail(path, size) -> Frame`: decode with a pixel cap, orient,
     scale. Explorer, Image and Media call it, then
     `rot_desktop::thumbs::store`.
   Features:
   - `icons` (png, svg via resvg) is the default and is what rot-ui uses;
   - `photo` adds jpeg, gif, webp, bmp, tiff, ico, tga, pnm, qoi, hdr,
     exr through `image`, plus lcms2 and kamadak-exif;
   - `heif` (libheif-rs), `avif` (dav1d through `image`'s native AVIF
     decoder) and `jxl` (jxl-oxide);
   - `raw` (camera RAW: DNG, CR2/CR3, NEF, ARW, RAF, ORF through `rawler` or
     LibRaw, whichever has fewer dependencies and wider camera coverage; pick
     one and record the reason).
   The packaged apps enable every feature: format breadth comes before
   binary size, while rot-ui keeps only `icons`.
   Decoding is pure: no threads, no caches.
2. rot-ui `Image::load` and the icon loader call `rot_codec`; remove the
   `png`/`resvg` direct dependencies from rot-ui.
   `rot_desktop::thumbs` writes through `rot_codec::encode`; remove
   `png` from rot-desktop.
3. Explorer thumbnails:
   - image files get freedesktop thumbnails (`rot_desktop::thumbs`,
     generated on a pool of 2 through `Waker::spawn_job`, `photo`
     feature);
   - `TableModel::thumbnail` and `IconGrid` show them.
   Narrow gap `explorer-views` to "documents and videos".
4. Tests:
   - decode of one fixture per format (tiny files under
     `crates/rot-codec/tests/data`);
   - EXIF orientation 1–8 maps pixels correctly;
   - an ICC fixture converts;
   - `max_pixels` downscales;
   - a thumbnail round trip through `thumbs`.

**Acceptance:**
- `cargo test -p rot-codec -p rot-ui -p rot-desktop -p rot-explorer`
- `cargo machete`
- `cargo tree -p rot-ui -e normal | rg 'image v'` finds nothing, because
  rot-ui stays lean.

**Rules:** R.

### APP-Image (phase 8, lane A): `docs/plans/image.md`
Extract `rot_ui::Zoom` from `ImageView`: fit modes, zoom steps, zoom
around a point, pan clamping. `ImageView` and later Reader's DocView use
it. Decoding and thumbnails come from P1. Decoded images are kept in a
`rot_base::Lru` bounded by bytes.

**Files:** `apps/rot-image/**`, plus `crates/rot-ui/src/{zoom.rs (new),widgets/image_view.rs,lib.rs}`, and the packaging lines.

### APP-Editor (phase 8, lane B): `docs/plans/editor.md`
The `TextArea` editing commands go into rot-ui (`textarea/ops.rs`):
- line duplicate, move, delete and join;
- toggle comment with a token;
- bracket match and auto-close;
- indent and unindent of the selection;
- case changes;
- line sort;
- trailing whitespace trim;
- a completion popup API (`TextArea::complete(items)` through
  `WidgetPopup`).
Calculate and future apps then reuse them.

**Files:** `apps/rot-editor/**`, plus `crates/rot-ui/src/textarea/**`, and the packaging lines.

### APP-Reader (phase 9, lane A): `docs/plans/reader.md`
Uses `rot_ui::Zoom` and `Canvas`. The tile cache is a `rot_base::Lru`.

**Files:** `apps/rot-reader/**`, and the packaging lines.

### APP-Calculate (phase 9, lane B): `docs/plans/calculate.md`
Uses Editor's `TextArea` commands.

**Files:** `apps/rot-calculate/**`, and the packaging lines.

### APP-Media (phase 10, lane A): `docs/plans/media.md`
Uses rot-codec covers and `VideoSurface`.

**Files:** `apps/rot-media/**`, and the packaging lines.

### APP-Calendar (phase 10, lane B): `docs/plans/calendar.md`
Builds `rot_core::recur` (RFC 5545 RRULE on jiff) and an iCalendar module
in rot-core. Clock's alarm repeats move onto `recur` (`apps/rot-clock`
next-ring computation).

**Files:** `apps/rot-calendar/**`, `crates/rot-core/src/{recur.rs,ical.rs,lib.rs}`, the `apps/rot-clock` repeat code, and the packaging lines.

### APP-Secrets (phase 11, lane A): `docs/plans/secrets.md`
**Files:** `apps/rot-secrets/**`, and the packaging lines.

### APP-Fonts (phase 11, lane B): `docs/plans/fonts.md`
**Files:** `apps/rot-fonts/**`, and the packaging lines.

### APP-Color (phase 12, lane A): `docs/plans/color.md`
**Files:** `apps/rot-color/**`, and the packaging lines.

The packaging lines (PKGBUILD, catalog, `rot-mimeapps.list`) are shared
by the two app lanes of a phase. Each lane appends only its own block or
entry. Conflicts are append-only and the integrator keeps both.

### Z1: final review and close-out (phase 13, alone)

An Opus-reviewed Sonnet pass over the whole tree:
1. `check-comments`, `check-canon`, `check-gaps` and `check-packaging`
   pass.
2. `cargo clippy --workspace --all-targets -- -D warnings` and
   `cargo test --workspace` pass, once.
3. Every app:
   - has a schema;
   - opens Preferences from `--preferences`;
   - appears in Settings search;
   - is packaged through `_rot_ui_app`;
   - is in `rot-apps`;
   - registers its MIME defaults.
4. ARCHITECTURE:
   - Workspace, Packages, Status (headless level only), Gaps and the
     Audit ledger match the tree;
   - delete this wave's plan files whose results ARCHITECTURE now
     records.
5. Leftovers from A7 (ux-cohesion acceptance lines still failing) are
   fixed here.
6. The report lists the V1 steps that the apps added.
