# Application plans

One plan per missing application, plus `rot-ui-gaps.md` (built first, by
one builder). These are build briefs: `docs/ARCHITECTURE.md` stays the
contract and is updated in the same commit as the code (Workspace row,
Packages row, Status row, Gaps rows).

Every brief carries the owner's rule: **refactor over patch**. When an app
needs something a shared crate does badly or twice, fix it there (one
implementation per concern) instead of working around it locally, and say
in the commit what was replaced.

## Shared skeleton (copy `apps/rot-monitor`)

```
apps/rot-<app>/
  Cargo.toml          bin rot-<app>; features default = ["accessibility"] → rot-ui/accessibility;
                      rot-ui { default-features = false }, rot-core, rot-desktop, rot-sys, anyhow, serde
  data/<app>.toml     documented defaults == compiled defaults (unit test)
  data/org.rot.<App>.desktop
  src/main.rs         USAGE, argv parsing (exit 2 on bad usage), run(): load_config → tokens →
                      Ui::new → App::build → check_display → run(WindowSpec::toplevel(..))
  src/config.rs       Component { name, schema: 1, migrations }, #[serde(deny_unknown_fields, default)],
                      KEYS: &[KeyDef], validate(), load(); tests: shipped == default, unknown key rejected
  src/app.rs          struct implementing rot_ui::App: build(), command(&str), config_changed → reload
                      (rot_ui::load_config keeps the last good value), message() for worker results
```

- Menus: `standard_menu_bar(MenuSpec { file, edit, view, menus, help, .. })`;
  keys: `bind_keys(ui, &cfg.keys, KEYS)` again after each reload; problems
  go to the `StatusBar` with `Tone::Urgent` as `file: key: message`.
- Help/About: `standard::help_dialog`, `about_dialog`.
- Work off the UI thread: `Waker::spawn_job(name, job)` for one-shot work,
  a named thread + `Waker::send` / `send_latest` for streams,
  `send_after` for ticks and debounce. Never block `event`/`message`.
- External programs only through `rot_sys::process::Cmd` (absolute path,
  argv, secrets on stdin). Writes through `rot_sys::fsutil::atomic_write`.
- Preferences: a modeless dialog (`DialogBody::Custom`) whose widgets write
  `~/.config/rot/<app>.toml` keys with `rot_core::config::set_key`; the
  watch then reloads them like any external edit (one path, not two).
- Non-configuration state (recent files, positions, window size):
  `~/.local/state/rot/<app>/state.toml`, written atomically, bounded.
- Errors: one or two lines, what/why/what to do; destructive actions via
  `MessageDialog::confirm(..).change(line)`. No `unwrap`/`expect`/`panic`
  outside tests.
- Anything knowingly left out is a `ROT-GAP(<app>-<topic>)` marker at the
  exact place plus a row in the Gaps table (`ci/rot-dev.py check-gaps`).
  Each plan lists its allowed gaps; nothing else may be missing.
- Verification per checkpoint: `cargo build -p rot-<app>`,
  `cargo clippy -p rot-<app> --all-targets -- -D warnings`,
  `cargo test -p rot-<app>` (targeted tests on parsers and models only).
  No VM or screenshot loops.

## Packaging (one `PKGBUILD`, `arch/pkgbuilds/rot/PKGBUILD`)

Per app: add the name to the header comment and `pkgname=(..)`, `-p rot-<app>`
to both `cargo build` and `cargo test` in `build()`/`check()`, new
`makedepends` (e.g. `clang` for bindgen), and a `package_rot-<app>()`:

```bash
package_rot-<app>() {
  pkgdesc='Rot <App>: …'
  depends=(gcc-libs glibc fontconfig libxkbcommon rot-data inter-font …)
  optdepends=('orca: screen reader (rot-<app> exports AT-SPI via AccessKit)' …)
  cd "$pkgbase-$pkgver"
  install -Dm755 target/release/rot-<app> -t "$pkgdir/usr/bin"
  install -Dm644 apps/rot-<app>/data/<app>.toml -t "$pkgdir/usr/share/rot"
  install -Dm644 apps/rot-<app>/data/org.rot.<App>.desktop -t "$pkgdir/usr/share/applications"
}
```

Default handlers for the Rot session go in
`arch/defaults/xdg/rot-mimeapps.list` (`[Default Applications]`, shipped by
`rot-defaults` into `/usr/share/rot/xdg`, an `XDG_CONFIG_DIRS` entry with
`XDG_CURRENT_DESKTOP=rot`); create the file if it does not exist yet.

## Catalog (`arch/catalog.toml`)

The session core stays in `[[desktop]] id = "rot"` (`rot = [...]`). The apps
go into one individually deselectable group; the first app to land creates
it and adds `"rot-apps"` to the `standard` and `workstation` profiles
(after `"desktop-base"`); later apps only append to its `rot` list:

```toml
[[group]]
id = "rot-apps"
name = "Rot applications"
category = "desktop"
description = "Rot's editor, viewers, media player and desktop utilities."
rot = ["rot-<app>"]
```

Arch packages an app needs at runtime are `depends` of its own package, not
catalog entries.
