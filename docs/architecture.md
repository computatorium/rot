# Rot architecture

Rot is a NixOS distribution: ordinary NixOS modules, one explicit flake, one
Rust crate. This document is the contract between the parts of the source
tree. Operating instructions are in the other files in `docs/`.

## Pins

| Input | Revision | Why |
|---|---|---|
| `nixpkgs` | `dd3cfcafd3168dacca0c76edcb40f60247041ade` (nixos-26.11, "Release NixOS 26.11", 2026-12-03) | Stable release branch for a daily driver: backported security fixes, no breaking changes within the release. Supported until 2027-06-30; Rot moves to 27.05 before then. |
| `apple-silicon` | `63771ad9cbd476931681191c1b93cd9a8a497dc0` (nix-community/nixos-apple-silicon `main`, 2026-12-07) | First line with boot-time peripheral firmware loading from the ESP (pure evaluation, no firmware in the store). `inputs.nixpkgs.follows = "nixpkgs"`; its unused `flake-compat` input follows `""`. Upstream tests `main` against nixos-unstable (its own lock is unstable `c555305`); at these pins the Asahi kernel toolchain (rustc 1.99, bindgen, buildUBoot), mesa 26.3.1, m1n1 2.0.1, asahi-audio and speakersafetyd are identical on nixos-26.11, and every option its modules use exists there. Each bump is reviewed against 26.11. |

Package manager: `nix.package = lib.mkDefault pkgs.lixPackageSets.stable.lix`
(Lix 2.95 at this pin), rebuild tool `config.system.build.nixos-rebuild`
(nixos-rebuild-ng built against `config.nix.package`).

`flake.lock` and installer lock seeds are generated metadata; see
`docs/release.md` for the exact commands.

## Source layout

| Path | Responsibility |
|---|---|
| `flake.nix` | Outputs: `lib`, `nixosModules`, `nixosConfigurations`, `packages`, `checks` (the crate's build and tests), `apps`, `devShells`, `templates`, `formatter`. |
| `lib/default.nix` | `mkSystem`, catalog projection (`catalogJson`), `sourceInfo`. |
| `catalog.nix` | Desktops, groups, themes, machine profiles: data only. |
| `modules/options.nix` | Every `rot.*` option, catalog defaults and assertions. |
| `modules/base/` | Nix/Lix, networking, admin, editor, help, boot, management command, automatic updates (`updates.nix`), compatibility, `settings.nix` (rot.json), `schema.nix` (schema and agent files). |
| `modules/platforms/` | `pc.nix`, `apple-silicon.nix`, `vm.nix` (also the `vmVariant` of every host). |
| `modules/hardware/` | Machine profiles, laptop policy, NVIDIA choice, safe graphics entry, touchpad defaults, fingerprint reader list. |
| `modules/appearance/` | Shared appearance: fonts, GTK/Qt/icon/cursor defaults, console colors, Plymouth and login branding. |
| `modules/desktops/` | One file per profile, plus `common/` shared pieces. |
| `modules/groups/` | One file per application group. |
| `pkgs/` | `pkgs/default.nix` (package set), `pkgs/rot/` (crate + wrappers). Every flake input and crate, build profiles and the rule for adding one: `docs/dependencies.md`. |
| `assets/` | `palette.nix`, `logo/`, `icons/`, `splash/`. |
| `themes/` | `lib.nix` (template rendering), `palettes/`, `fonts.nix` (font catalog), `toolkits.nix` (per-desktop toolkit matrix), `gtk/`, `qt/`, per-desktop templates under `themes/<desktop>/`. |
| `hosts/` | Reference hosts `pc` and `macbook-pro-m1`. |
| `templates/` | `host/` (installed /etc/nixos), `project-shell/`. |
| `images/` | `installer-common.nix`, `pc-iso.nix`, `apple-iso.nix`, `apple-silicon/` (Asahi package), `vm/` (qcow2 image and `nix run .#vm`, docs/vm.md), `firstboot.nix` (first start of preinstalled images). |
| `release/` | `release.nix` metadata, `manifest.nix`, small scripts, `builders.nix`. |

## Options (`modules/options.nix`)

```
rot.release                 read-only; set by nixosModules.default from lib.sourceInfo
                            { version, flakeUrl, rev, narHash, lastModified,
                              nixpkgs = { rev, narHash, lastModified },
                              apple-silicon = { ... }, cache, stateVersion }
rot.platform                "pc" | "apple-silicon" | "vm"   (default from nixpkgs.hostPlatform:
                            aarch64 → apple-silicon, else pc; mkSystem sets it explicitly;
                            vm on either architecture; assertion: only x86_64-linux and
                            aarch64-linux are supported)
rot.host.{name,flake,input,source}   source: null | the host flake source (hostSource = self)
rot.settingsFile            null | path; default <host.source>/rot.json when that file exists
rot.catalogJson             internal, read-only; set by nixosModules.default
rot.desktop                 catalog desktop id, default "sway"
rot.groups.<id>.enable      default = catalog default for the desktop preset, if applicable
rot.appearance.theme        "rot" | "native"
rot.appearance.palette      palette id, default "rot-minimal" (themes/palettes, /etc/rot/palettes.json)
rot.appearance.accent       "palette" | named accent | "#rrggbb", default "palette"
rot.appearance.mode         "dark" | "light"  (system default, login and splash; must be a
                            variant of the palette)
rot.appearance.fonts.{ui,monospace,serif,emoji}  catalog ids (themes/fonts.nix); default
                            the desktop's own fonts, else Inter, JetBrains Mono, DejaVu Serif,
                            Noto Color Emoji (docs/fonts.md)
rot.appearance.fonts.size   points, 6-24; default the desktop's native size
rot.appearance.fonts.coverage  "auto" | "basic" | "full"
rot.boot.splash             bool, default true
rot.boot.safeGraphics       bool, default on PCs: a nomodeset copy of the default boot entry
rot.hardware.machine        null | catalog machine id
rot.hardware.laptop         bool
rot.hardware.nvidia         "none" | "open" | "proprietary"
rot.hardware.internalDisplay  null | { name; scale; }
rot.updates.automatic       bool, default true (modules/base/updates.nix, docs/updating.md)
rot.updates.schedule        "daily" | "weekly"
rot.updates.{minBattery,minFreeSpace,notify}   50 (%), 5 (GiB), true
rot.foreign.{packages,repos,users}  see docs/foreign-packages.md
rot.cache.{substituters,trustedPublicKeys}
rot.packages                read-only attrset (see below)
rot.installer.enable        internal; true only in installer images (ISO boot instead of
                            systemd-boot, no management state, console session)
rot.installer.firstBoot     internal; preinstalled images (images/firstboot.nix): start in
                            multi-user.target and run `rot-install --firstboot` on tty1
rot.session.themeApply      internal; package whose main program is installed as /etc/rot/theme-apply
```

Nothing requires `mkSystem`: `nixosModules.default` is all of Rot as plain
modules, and every option above has a default (docs/vanilla-nixos.md).

### Settings file (`rot.json`, `modules/base/settings.nix`)

`rot.json` in the host flake mirrors a fixed part of the option tree and
holds explicit choices only:

```json
{
  "desktop": "plasma",
  "appearance": { "theme": "native", "mode": "light" },
  "boot": { "splash": false },
  "hardware": { "machine": "apple-j293", "nvidia": "none", "laptop": true },
  "groups": { "office": { "enable": true }, "gaming": { "enable": false } },
  "foreign": { "packages": { "arch": [ "spotify" ] } }
}
```

Allowed keys: `desktop`, `appearance.{theme,palette,accent,mode}`,
`appearance.fonts.{ui,monospace,serif,emoji,size,coverage}`, `boot.splash`,
`hardware.{machine,nvidia,laptop}`, `updates.{automatic,schedule}`, `groups.<catalog id>.enable`,
`foreign.{packages,repos}.<distro>`, and `packages`, a list of Nixpkgs attribute
paths (`"kdePackages.kate"`) that is not an option: `settings.nix` resolves
each with `lib.attrByPath` on the host's `pkgs` into
`environment.systemPackages`, and an assertion names entries that are not
derivations. `settings.nix` reads `rot.settingsFile` with
`builtins.fromJSON` (an empty file is `{}`) and defines each present, well-typed key as an ordinary
definition of `rot.<key>` (normal priority, one static `mkIf` per key, so
the attribute structure never depends on the file). The same value set in
a `.nix` file is a conflict for single-valued options (lists such as
`foreign.packages` merge); `lib.mkForce` in Nix wins. Unknown keys, keys
written with dots, non-objects and wrong types fail assertions that list
the allowed keys. Value checks (desktop exists, theme offered by the
desktop, group applicable, machine for this platform) are the assertions
in `options.nix`. The `rot` command validates the same rules before it
writes, using `/etc/rot/catalog.json`, and writes sorted, two-space JSON
with a final newline.

Desktop presets: `lean` (sway, hyprland, niri, i3, awesome, bspwm, openbox),
`full` (plasma, gnome, xfce, lxqt, mate, cinnamon), `console`.

Useful predicates inside modules:

```nix
catalog = import ../../catalog.nix;            # adjust relative path
d = catalog.desktops.${config.rot.desktop};
d.preset == "lean"; d.display == "wayland" | "x11" | "none";
config.rot.groups.files.enable
```

## Packages (`config.rot.packages`)

Defined in `modules/base/packages.nix` as
`import ../../pkgs { inherit pkgs; nix = config.nix.package; nixos-rebuild = config.system.build.nixos-rebuild; }`.

| Attribute | Source | Contents |
|---|---|---|
| `rot` | `pkgs/rot/wrappers.nix` | `bin/rot`, completions |
| `rot-install` | same | `bin/rot-install` (installer images only) |
| `rot-branding` | `assets/logo/package.nix` | `share/rot/branding/{rot-mark,rot-wordmark,rot-lockup}{,-dark,-light}.svg`, PNG exports `share/rot/branding/png/<name>-<size>.png`, `share/pixmaps/rot.png`, `share/icons/hicolor/scalable/apps/rot.svg` |
| `rot-icons` | `assets/icons/package.nix` | `share/icons/Rot-Dark`, `share/icons/Rot-Light` (Freedesktop themes inheriting Papirus-Dark / Papirus-Light, then hicolor) |
| `rot-plymouth` | `assets/splash/package.nix` | `share/plymouth/themes/rot/` (theme name `rot`) |
| `rot-gtk-theme` | `themes/gtk/package.nix` | `share/themes/Rot{,-Dark}` (GTK3 on adw-gtk3, plus xfwm4/openbox-3/metacity-1 where provided) |
| `rot-qt-colors` | `themes/qt/package.nix` | `share/color-schemes/Rot{Dark,Light}.colors` (KDE), `share/qt5ct/colors/Rot-*.conf`, `share/qt6ct/colors/Rot-*.conf`, `share/lxqt/palettes/Rot-*` |

Each `package.nix` is called with `pkgs.callPackage`; `rot-branding` is
passed explicitly where listed in `pkgs/default.nix`. The theme packages
default to Rot Minimal; modules call them with
`.override { appearance = config.rot.appearance; }` (the splash with
`.override { palette = ...; }`).

## Palette and templates

`themes/palettes/default.nix` holds the palettes: Rot's own from
`assets/palette.nix` (every role set exactly) and the tinted-theming
base16/base24 schemes from `themes/palettes/schemes.json` (regenerated by
`themes/palettes/update.sh <rev>`). `resolve` turns
`rot.appearance.{theme,palette,accent,mode}` into a "look": its modes, the
base16 colours, roles (`background surface selection separator unfocused
muted text urgent warning success accent accentText accentFg focused` plus
fonts), ANSI 0–15, console colours and the GNOME accent. `problems` gives
the assertion messages, with close matches. docs/theming.md has the role
table.

`themes/lib.nix` renders templates:

```nix
themeLib = import ../../themes/lib.nix { inherit lib pkgs; };
look = themeLib.look config.rot.appearance;
themeLib.mkThemeTree look {
  name = "sway";                       # derivation name suffix
  templates = { "sway.conf" = ../../themes/sway/sway.conf.in; ... };
  native = { "sway.conf" = ../../themes/sway/native.conf; };   # used for theme = "native"
}
# => derivation with <mode>/<file> for each mode of the look; for a
#    one-variant palette the other mode is a link to it.
```

Templates use `@token@` placeholders for every role (`@background@`,
`@accent@`, ...), `@hexRole@` without `#`, `@base00@` ... `@base0F@`,
`@ansi0@` ... `@ansi15@`, `@mode@`, `@theme@`, `@palette@`, `@accentName@`,
`@gtkTheme@` (`Rot-Dark`), `@iconTheme@` (`Rot-Dark`), `@kdeColors@`
(`RotDark`), the fonts (`@font@`, `@monoFont@`, `@fontSize@`, ...) and the
bar and menu sizes that follow the font (`@barHeight@`, `@barHeightPx@`,
...). Native files are copied unchanged for both modes.
`themeLib.fontRendering rot.hardware.internalDisplay` gives the
antialiasing and hinting every desktop writes into its own settings.

## Runtime appearance switching

- System default: `/etc/rot/theme` → the active desktop's theme tree, i.e.
  `/etc/rot/theme/{dark,light}/<file>`.
- User preference: `$XDG_CONFIG_HOME/rot/appearance.conf`, one line
  `mode=dark` or `mode=light`. Written only by `rot theme` (or the user).
- User active link: `~/.local/state/rot/theme` → `/etc/rot/theme/<mode>`.
  Created at user-manager start by `systemd.user.tmpfiles.rules`
  (`L %h/.local/state/rot/theme - - - - /etc/rot/theme/<system mode>`; `L`
  never replaces an existing link) and retargeted by the apply program.
- Window-manager configs include files from `~/.local/state/rot/theme/`
  (never from a store path), so a mode change needs only a reload.
- `rot theme light|dark|toggle` validates, writes the preference, then runs
  `/etc/rot/theme-apply <mode>` (installed from `rot.session.themeApply`) in
  the user's session environment. The apply program belongs to the desktop
  module: it retargets the user link and invokes the desktop's own
  settings/reload mechanism (gsettings/dconf, `swaymsg reload`,
  `plasma-apply-colorscheme`, `xfconf-query`, `i3-msg reload`, ...). It
  needs no root, no rebuild and no network, and exits non-zero with a
  message on stderr if the session is not running.
- Boot splash and login screen use `rot.appearance.mode` only; a user toggle
  never rebuilds the initrd.

Shared GTK/icon/cursor/font defaults are set by `modules/appearance/default.nix`
for every graphical profile through supported mechanisms: the system dconf
profile (`programs.dconf.profiles.user.databases`) for
`org.gnome.desktop.interface` (gtk-theme, icon-theme, color-scheme,
cursor-theme, font-name, monospace-font-name, accent-color = 'slate'),
`/etc/xdg/gtk-3.0/settings.ini` and `gtk-4.0/settings.ini` for X11 sessions
without a settings daemon, and `qt.*` for non-KDE profiles. Full desktops
override what their own settings system owns.

## Desktop module contract (`modules/desktops/<id>.nix`)

```nix
{ config, lib, pkgs, ... }:
let cfg = config.rot; in
{
  config = lib.mkIf (cfg.desktop == "<id>") (lib.mkMerge [ { ... } ]);
}
```

Each profile is responsible for:

1. Session: upstream module enablement with the catalog `session` as
   `services.displayManager.defaultSession`, exactly one login manager
   (`login` in the catalog), Xorg/XWayland as appropriate.
2. Scoped portals: `xdg.portal.extraPortals` and
   `xdg.portal.config.<session-desktop-name>` routing every applicable
   interface. wlroots compositors: ScreenCast/Screenshot → `wlr`, the rest →
   `gtk`; Secret → `gnome-keyring` where the keyring is used.
3. Capabilities the window manager lacks (lean presets), via
   `common/lean*.nix`: terminal, launcher with desktop-entry discovery,
   notifications, lock, idle, screenshots, clipboard, status bar with
   network/audio/display/power controls, polkit agent, keyring.
4. Appearance adapter: `rot.session.themeApply` and the theme tree linked at
   `/etc/rot/theme`, built with `themes/lib.nix` from templates under
   `themes/<id>/`. For `rot.appearance.theme = "native"` the profile keeps
   upstream visuals but still supports dark/light switching natively.
5. App shortcuts and menus only for enabled groups: e.g. bind `$mod+b` to the
   browser only when `rot.groups.web.enable`. Never leave a prominent command
   pointing at a removed program.
6. Default application mapping is owned by groups via
   `xdg.mime.defaultApplications`; profiles do not set group MIME types.

## Group module contract (`modules/groups/<id>.nix`)

```nix
{ config, lib, pkgs, ... }:
let cfg = config.rot; catalog = import ../../catalog.nix; d = catalog.desktops.${cfg.desktop}; in
{
  config = lib.mkIf cfg.groups.<id>.enable { ... };
  # plus, for full desktops, removals when disabled:
  #   config = lib.mkMerge [ (mkIf enabled {...}) (mkIf (!enabled) { environment.gnome.excludePackages = [...]; }) ];
}
```

Lean presets get Rot's choices; full presets keep native applications and use
upstream exclusion options (`environment.plasma6.excludePackages`,
`environment.gnome.excludePackages`, `environment.xfce.excludePackages`,
`environment.lxqt.excludePackages`, `environment.mate.excludePackages`,
`environment.cinnamon.excludePackages`) when a group is disabled. Native
required components are not removable and are listed under `protected` in the
catalog. MIME defaults follow the group's handler.

## Management command (`rot`)

`/etc/rot/release.json` (written by `modules/base/management.nix`):

```json
{
  "name": "Rot", "version": "0.1.0", "flakeUrl": "github:…/rot" | null,
  "rev": "…" | null,
  "nixpkgs": { "rev": "…", "narHash": "…", "lastModified": 0 },
  "appleSilicon": { "rev": …, "narHash": …, "lastModified": … },
  "platform": "pc", "desktop": "sway", "theme": "rot", "mode": "dark",
  "splash": true, "machine": null, "nvidia": "none", "laptop": false,
  "groups": [ "desktop-tools", "files", "…" ],
  "stateVersion": "26.11",
  "host": { "name": "<attr>", "flake": "/etc/nixos", "input": "rot" }
}
```

`splash`, `machine`, `nvidia`, `laptop` and `groups` (enabled group ids,
sorted) are the effective settings; releases before rot.json lack them, and
the `rot` command treats their absence as "unknown". `/etc/rot/catalog.json`
is the catalog projection (`lib.catalogJson`, from `rot.catalogJson`); the
command reads it to list and validate choices without evaluating Nix.

Settings commands: `rot set|unset <key>`, `rot group enable|disable|reset`,
`rot install|remove` and `rot pkg add|remove` edit rot.json under the lock, validate it, write
it atomically (through `sudo install -T` + `sudo mv -T` when the directory
is root-owned), build, check that the build follows the file (release.json
of the result), and stage it (`boot`, or `switch` with `--now`; `rot pkg`
always switches). A failed or interrupted build restores the previous file;
`--no-apply` only writes. `rot get`, `rot group list` and `rot list` read
rot.json, release.json of the active and next-boot generations and the
catalog only. `rot option <name>` is one `nix eval --apply` (offline unless
an input is not in the store) on `nixosConfigurations.<host>` that returns type, value, default, example,
declarations and definitions as strings.

Generations carry `$out/rot/host-source` → the evaluated host flake source
(with `flake.lock`) and `$out/rot/release.json`. Rot serializes mutations
with `flock` on `/run/lock/rot.lock` (created by tmpfiles, mode 0644).
Build results are GC-rooted with `nix build --out-link
$XDG_STATE_HOME/rot/gcroots/system-<timestamp>`; staging uses
`sudo nixos-rebuild boot|switch --store-path <path>`. Lockfile backups go to
`/var/lib/rot/lock-backups/` (root, last 10 kept).

### Schema and agents

`modules/base/schema.nix` generates, at evaluation time and from the
evaluated option tree (`lib.optionAttrSetToDocList options.rot`), the
catalog, the palettes and `rot.settingsKeys` (settings.nix's whitelist):
`/etc/rot/schema.json` (every documented `rot.*` option, every rot.json
key, desktops, groups with platforms, machines, palettes, foreign
distributions and repository kinds) and `/etc/rot/rot.schema.json` (JSON
Schema 2020-12 of rot.json, `"$schema": "file:///etc/rot/rot.schema.json"`).
It installs `AGENTS.md` and `skills/rot/SKILL.md` under `/etc/rot/agents/`
and `rot.agentSetup` as `/etc/rot/agents/setup.json`, the per-user steps
(`json`, `link`, `append`, `run`) that the `ai-tools` and `editors` groups
(tables in `modules/groups/programs.nix`) declare for `rot agents setup`.

`rot mcp` (`src/manage/mcp*`) is a Model Context Protocol server over
stdio, newline-delimited JSON-RPC 2.0 with serde_json, dual-era
(`initialize` for 2024-11-05 … 2025-11-25, per-request `_meta` and
`server/discover` for 2026-07-28). Tools parse a `rot` command line and
run `dispatch` in process with descriptors 1 and 2 redirected to memfds,
so they share every check, the lock and the previews of the CLI; a reader
thread answers `ping` and turns `notifications/cancelled` into the
cancellation token. docs/agents.md and docs/editors.md are the user
documentation.

### Updates

`rot update` locks the newest Rot revision (`nix flake update <host.input>`),
reads the new source's `release/release.nix` version and `CHANGELOG.md`
(store path from `nix flake archive --json --dry-run`, no extra download),
prints the versions, the Nixpkgs dates and the changelog sections newer
than the next-boot generation's version, builds, prints a summary of `nix
store diff-closures` against the next-boot generation, and stages. Without
`--verbose` the context is quiet: Nix shows only its progress bar
(`--log-format bar`) and Rot no command lines.

Automatic updates (`modules/base/updates.nix`): `rot-update.timer`
(`OnCalendar` = `rot.updates.schedule`, `RandomizedDelaySec=1h`,
`Persistent`) starts `rot-update.service` (oneshot, root, SCHED_IDLE, idle
I/O, `After=graphical.target`), which runs `rot update --auto`: skip while
the lock is held, the host source differs from the next-boot generation's,
on battery below `minBattery`, on a metered connection (NetworkManager's
`Metered` property through `busctl`, never activating it), or with less
than `minFreeSpace` GiB in /nix; otherwise the same update for the next
boot only, then `Notify` on each user bus (`busctl --user` run as that
user through `systemd-run --uid`, no login session). `/etc/rot/updates.json` and
`<generation>/rot/updates.json` hold the settings; the outcome is
`/var/lib/rot-update/state.json`:

```json
{ "checked": 0, "skipped": { "at": 0, "reason": "…", "attention": false },
  "failure": { "at": 0, "count": 1, "error": "…" },
  "staged": { "at": 0, "path": "/nix/store/…", "generation": 42,
              "title": "Rot 0.2.0", "headline": "…" },
  "running": { "since": 0, "pid": 0 } }
```

Failures back off 1, 2, 4, then 7 days; a successful manual `rot update`
clears them. `rot status` (Updates section) and `rot doctor` (system area)
read these files only.

## Installer (`rot-install`)

Reads `/etc/rot/catalog.json` (the projection from `lib.catalogJson`, which
includes `release`: version, flakeUrl, rev, narHash, lastModified and the
nixpkgs/apple-silicon lock data used to seed the host `flake.lock`).
Writes an ordinary host flake from `templates/host` into `/mnt/etc/nixos`:

- `flake.nix` — inputs `rot.url = <release.flakeUrl>`, `nixpkgs.follows = "rot/nixpkgs"`;
  output `nixosConfigurations.<host> = rot.lib.mkSystem { … hostSource = self; }`.
- `configuration.nix` — users, locale, keyboard, time zone, networking, boot
  timeout, `system.stateVersion`; user-owned from then on.
- `rot.json` — only explicit choices: `desktop`, explicit
  `groups.<id>.enable`, appearance, splash, hardware choices.
- `rot.nix` — a commented module for Rot options written in Nix; the
  installer puts only `rot.hardware.internalDisplay` and
  `hardware.bluetooth.enable` there when they were chosen.
- `hardware-configuration.nix` — `nixos-generate-config --no-filesystems
  --show-hardware-config` output plus Rot-written `fileSystems`/LUKS by UUID
  (UUIDs chosen before formatting so the final system can be evaluated and
  checked before any write).

Passwords are set after `nixos-install` with `chpasswd` over stdin inside
`nixos-enter`; they never appear in files, arguments or logs.

## Host flake layout (installer output and `templates/host`)

`rot-install` generates these files itself (Rust, with proper Nix string
escaping); `templates/host` contains the same structure with neutral defaults
for manual installations via `nix flake init -t <rot>#host`.

```
/etc/nixos/
  flake.nix                   inputs and nixosConfigurations.<host>
  configuration.nix           ordinary settings, user-owned
  rot.json                    explicit Rot choices (rot set / group / install / pkg)
  rot.nix                     Rot options written in Nix
  hardware-configuration.nix  hardware scan + file systems
  flake.lock                  locked inputs
```

`flake.nix`:

```nix
{
  description = "Rot host <host>";
  inputs = {
    rot.url = "<release flakeUrl>";
    nixpkgs.follows = "rot/nixpkgs";
  };
  outputs = { self, rot, nixpkgs, ... }: {
    nixosConfigurations."<host>" = rot.lib.mkSystem {
      system = "x86_64-linux";            # or aarch64-linux
      platform = "pc";                    # or apple-silicon, vm
      hostName = "<host>";
      hostSource = self;
      inherit nixpkgs;
      modules = [ ./configuration.nix ./hardware-configuration.nix ./rot.nix ];
    };
  };
}
```

`configuration.nix` holds `networking.hostName`, `time.timeZone`,
`i18n.defaultLocale`, `console.keyMap`, `services.xserver.xkb.{layout,variant}`,
`users.users.<name>` (`isNormalUser`, `description`, `extraGroups = [ "wheel"
"networkmanager" ]`), optional `services.displayManager.autoLogin`,
`boot.loader.timeout` and `system.stateVersion`. `rot.json` holds only values
the user chose explicitly (`desktop`, `groups.<id>.enable` that differ from or
were explicitly confirmed against defaults, `appearance.*`, `boot.splash`,
`hardware.{machine,laptop,nvidia}`), read through `hostSource = self`; in a
Git repository it must be tracked. `rot.nix` holds what rot.json cannot
(`rot.hardware.internalDisplay`, upstream hardware enables such as
`hardware.bluetooth.enable`). No secret is ever written to these files.
