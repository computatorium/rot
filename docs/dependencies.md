# Dependencies

Rot depends on two flakes and ten Rust crates. Every dependency is a
mainstream, maintained project with wide use. Each one is listed here with
the reason it is used. A new dependency follows the rules at the end of this
file.

## Flake inputs

| Input | Why |
|---|---|
| `nixpkgs` | NixOS itself: modules, packages, `rustPlatform`, Lix. Pinned to a nixos-26.11 revision (docs/architecture.md, Pins). |
| `apple-silicon` | nixos-apple-silicon: the Asahi kernel, firmware loading, m1n1/U-Boot and audio for Apple Silicon Macs. Its `nixpkgs` follows ours. Its `flake-compat` input follows `""`, so it is never fetched or locked: only upstream's non-flake `default.nix` uses it. |

There is no flake-utils, flake-parts, rust-overlay, crane or naersk. The flake
iterates over its two systems with `lib.genAttrs`, and the crate builds with
the toolchain and `rustPlatform.buildRustPackage` of the pinned Nixpkgs.

## Rust crates

`pkgs/rot` is one crate: a library and two binaries, `rot` (management) and
`rot-install` (installer). On Linux it compiles 83 crates, all of them pulled
in by the ten direct dependencies below. `Cargo.lock` has 109 entries; the
rest are Windows, WASI and Redox crates that Cargo locks for every platform
and never builds here.

| Crate | Why |
|---|---|
| `anyhow` | Error values with context chains (`with_context`), the error type of every fallible function. |
| `clap` (`derive`, `wrap_help`) | Argument parsing for both commands. Default features stay on: coloured help and errors, suggestions for mistyped subcommands, help wrapped to the terminal width. |
| `clap_complete` | Bash, zsh and fish completions, generated from the same definitions at package build time (`rot completions`). |
| `serde` (`derive`), `serde_json` | rot.json, release.json, catalog.json, palettes.json, lockfiles, the MCP server's JSON-RPC, and the JSON output of `nix` and `lsblk`. |
| `ratatui` (`crossterm` backend only, no default features) | The installer's full-screen interface and the terminal size in `rot`'s package lists. Brings `crossterm` with it. |
| `libc` | System calls with no std equivalent: `statvfs`, `flock`, `poll`, `geteuid`, `memfd_create`, signal and process-group control for the installer's console (`sigaction`, `setsid`, `tcsetpgrp`). Already a dependency of `crossterm` and `mio`. |
| `signal-hook` | Safe signal handling: cancelling running steps on SIGINT/SIGTERM/SIGHUP and SIGWINCH for the installer. Already a dependency of `crossterm`; 0.3 matches its version. |
| `unicode-segmentation`, `unicode-width` | Cursor movement by grapheme and column widths in the installer's text fields. Both are already dependencies of `ratatui`, at the same versions. |

Where the transitive crates come from:

| Through | Crates |
|---|---|
| `clap` | clap_builder, clap_derive, clap_lex, anstream, anstyle, anstyle-parse, anstyle-query, colorchoice, is_terminal_polyfill, utf8parse, strsim, heck, terminal_size |
| `serde`, `serde_json` | serde_core, serde_derive, itoa, memchr, zmij |
| Procedural macros | proc-macro2, quote, syn (2 and 3: derive_more and strum_macros have not moved to syn 3 yet), unicode-ident |
| `ratatui` | ratatui-core, ratatui-widgets, ratatui-crossterm, instability, darling (+ darling_core, darling_macro, ident_case), indoc, strum, strum_macros, kasuari, thiserror, thiserror-impl, compact_str, castaway, rustversion, static_assertions, ryu, itertools, either, lru, hashbrown, foldhash, allocator-api2, equivalent, unicode-truncate, line-clipping, bitflags, cfg-if |
| `crossterm` | mio, log, signal-hook-mio, signal-hook-registry, parking_lot, parking_lot_core, lock_api, scopeguard, smallvec, rustix, linux-raw-sys, errno, derive_more, derive_more-impl, convert_case, rustc_version and semver (its build script), document-features, litrs |

About three quarters of the crates come with `ratatui` and `crossterm`. They
are kept: they are the standard Rust terminal stack, the installer is built on
them, and their features are already at the minimum (`ratatui-crossterm`
enables crossterm's default features, `derive_more` included, and Cargo
features cannot be turned off from a dependent). Dropping clap's colour
support would remove six small crates and saved no measurable build time, so
it stays.

## Build profiles

Chosen by measuring the whole crate on a 4-core x86-64 builder with other
work running (Rust 1.97 with Cargo, 1.99 in Nix; times vary by ±15%):

| Build | Before | After |
|---|---|---|
| `cargo build`, cold | 26 s, 64 MB binaries, 989 MB `target/` | 23 s, 22 MB binaries, 593 MB `target/` |
| `cargo test`, cold | 28 s | 21 s |
| `cargo build --release`, cold | 49 s wall, 155 s CPU | 35 s wall, 111 s CPU |
| Nix `rot-unwrapped` (build + check phase) | 66 s + 35 s | 51 s + 22 s |
| `rot` text section in Nix | 3.30 MB | 2.96 MB |

- `[profile.dev]`: `debug = "line-tables-only"` for the crate (panics and
  debuggers still show file and line) and no debug info for dependencies.
  Cold and incremental builds and `cargo test` all get faster and `target/`
  shrinks by 40%.
- `[profile.release]`: `opt-level = "s"`, no LTO, Cargo's default codegen
  units. Of the variants measured (thin LTO with 4 or 16 units, fat LTO with
  one unit, `panic = "abort"`, opt-level 2 and 3 without LTO), this one
  compiles fastest and is smaller than every variant without LTO. LTO saved
  2–6% of the code and made the release build 40% to twice as slow. Rot's
  work is spawning `nix` and reading its JSON, so code speed does not show.
  Panics unwind, so `Drop` cleanup such as removing temporary files still
  runs, and a panic in one thread does not abort the whole process.
- No `strip` setting: Nixpkgs turns Cargo's stripping off and strips debug
  info itself, keeping symbol names so that `RUST_BACKTRACE=1` output is
  readable in bug reports.
- `test = false` on the binaries and `doctest = false`: the tests are unit
  tests in the library. The binaries are thin `main` functions, and their
  empty test harnesses cost a compile and link each in the Nix check phase.
  The crate is an application and has no doc examples.

## Nix packaging

- `pkgs/rot/package.nix` builds both binaries in one derivation with
  `rustPlatform.buildRustPackage`: `rot` in `out` and `rot-install` in
  `installer`. Its source is only `Cargo.toml`, `Cargo.lock` and `src/`, so
  edits to docs, modules or the wrappers never recompile the crate. The check
  phase runs the unit tests with the release profile and reuses the compiled
  dependencies.
- `pkgs/rot/wrappers.nix` adds the tools each binary runs through
  `ROT_TOOLS_PATH`: Nix, nixos-rebuild, systemd and coreutils for `rot`; the
  partitioning, file system, encryption, NTFS resizing, console font, network
  and PCI tools for `rot-install`. A tool belongs there only when the crate
  runs it. Changing the system's Nix or rebuild tool rebuilds only the
  wrapper.
- `rot`'s closure is 443 MiB, almost all of it Lix, systemd, Python (for
  nixos-rebuild-ng) and glibc, which every NixOS system already has. What Rot
  adds to a system is `rot-unwrapped` (4.5 MiB, completions included) and a
  wrapper of a few kilobytes.
- `checks.<system>` builds `rot` and `rot-install`, so `nix flake check`
  compiles the crate and runs its tests without building any system or image.

## Adding a dependency

1. Use std or a crate already listed here first. A few lines of code are
   better than a crate.
2. A new crate must be mainstream and maintained (widely used, an established
   team, recent releases), must work with `rust-version` in Cargo.toml, and
   must not build C code, link a native library, or bring an async runtime.
   Turn its default features off and enable only what is used.
3. Compare `cargo tree -e normal,build --prefix none | sort -u | wc -l` and a
   cold `cargo build` before and after, and update the counts in this file.
4. A flake input must be essential and maintained; its `nixpkgs` follows ours
   and its unused inputs follow `""`. Prefer something already in Nixpkgs.
5. Add the dependency to the tables above with one line saying why.
