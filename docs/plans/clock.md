# Rot Clock (`apps/rot-clock`)

World clocks, alarms, timers and a stopwatch. Parity: GNOME Clocks (+
KClock). Alarms and timers fire with the window closed, through systemd
user timers: no resident daemon.

**Status: built** (`apps/rot-clock`, on the core). This plan is the
feature reference. Wave 2 changes it in three places:
- **C3**: the configuration moves to `data/clock.schema.toml`, and the
  hand-built preferences dialog and `KEYS` are deleted;
- **D1**: alarms become `rot-alarm-<id>.timer` files that trigger the
  packaged template `rot-alarm@.service`;
- **APP-Calendar**: the repeat-day computation moves onto
  `rot_core::recur`.
Nothing else is planned for Clock.

## Features

- World: list of places (city/zone) with current time, date offset
  ("Tomorrow", "+5 h"), day/night marker; add via a searchable `Table` of
  every IANA zone from `/usr/share/zoneinfo/tzdata.zi` (+ city names
  from `zone1970.tab` comments), remove, reorder (Alt+Up/Down); local
  time big at the top. Updates once per minute aligned to :00
  (`send_after` to the next minute), per second only while seconds are
  shown (`clock.seconds`).
- Alarms: time (`TimeEdit`), repeat days (seven `Checkbox`es, none
  = once), label, snooze minutes, ring duration, enabled `Switch`;
  list sorted by next ring with "in 7 h 12 min". Each enabled alarm is a
  user timer: `~/.config/systemd/user/rot-alarm-<id>.timer` (`OnCalendar=
  Mon,Tue *-*-* 07:30:00`, `Persistent=false`, `AccuracySec=1s`,
  `WakeSystem=` from `clock.wake_system`, `Unit=rot-alarm@<id>.service`; the
  packaged template runs `/usr/bin/rot-clock --ring alarm %i`); written atomically,
  then `systemctl --user daemon-reload` and `enable --now` / `disable
  --now` through `Cmd`. One-shot alarms disable themselves after ringing.
  The app reconciles unit files with `clock.toml` state at start (adds
  missing, removes stale `rot-alarm-*` files it owns, reports each).
- Ringing (`rot-clock --ring alarm|timer <id>`, no window): sends a
  notification with actions Stop / Snooze (`rot_desktop::notify`, urgency critical,
  `resident`), plays `clock.sound` in a loop with `pw-play` (PipeWire)
  until Stop, Snooze, notification dismissal or `ring_minutes`; Snooze =
  `systemd-run --user --on-active=<snooze>m --unit rot-snooze-<id>
  /usr/bin/rot-clock --ring alarm <id>`.
- Timers: several concurrent countdowns (presets 1, 3, 5, 10, 15, 30 min
  + custom h/m/s `SpinBox`es, label), start/pause/resume/reset, shown with
  a `Progress` bar; a running timer is a transient unit `systemd-run
  --user --on-active=<secs> --unit rot-timer-<id> … --ring timer <id>`,
  pause = `systemctl --user stop` + remaining time stored; the window
  shows remaining time from the stored deadline (no in-app timing
  authority).
- Stopwatch: start/stop/reset, laps (`Table`: lap, lap time, total,
  ± vs best), 10 ms display updates only while visible and running;
  copy laps as text. In-app only (like GNOME Clocks).
- Keyboard: Ctrl+1..4 pages, Space start/stop stopwatch/timer, `l` lap,
  Delete removes the selected place/alarm/timer, Ctrl+N new on the page.

Allowed gaps: none beyond `clock-wake-system` if `WakeSystem=` needs
privileges the user lacks (then the toggle explains and stays off).

## Crate layout

```
src/main.rs      argv: [world|alarms|timers|stopwatch] | --ring alarm|timer <id> | --help
src/config.rs    SCHEMA (data/clock.schema.toml), semantics(); the WakeSystem= probe is a schema check hook
src/state.rs     ~/.local/state/rot/clock/state.toml: places, alarms, timers (id, label, deadline,
                 remaining, running); atomic writes; the only writer is the app (ring mode
                 reads it and updates one-shot alarms under rot_sys::lock)
src/zones.rs     zone list from tzdata.zi + zone1970.tab; jiff for conversions
src/units.rs     systemd unit file text (pure, tested), install/remove/reconcile via Cmd
src/ring.rs      --ring: notification + pw-play loop + action wait (no rot-ui)
src/app.rs       Clock: SidebarStack pages, ticking, dialogs
src/pages/{world,alarms,timers,stopwatch}.rs
```

## Widgets

`SidebarStack` [World, Alarms, Timers, Stopwatch] (no menu bar; a
`Toolbar` with New, Delete, and the page's actions) · `StatusBar`. World:
big `Label` (style override `FontRole` large) + `Table` (place, time,
offset). Alarms: `Table` (time, repeat, label, enabled) + edit dialog
(custom body: `TimeEdit`, 7 `Checkbox`, `TextInput`, `SpinBox`, `Switch`).
Timers: per timer a row `Container` (label, remaining `Label`,
`Progress`, `Button`s). Stopwatch: big `Label`, `Button`s, laps `Table`.
Zone chooser: dialog with `SearchField` + `Table`.

## Configuration (`data/clock.schema.toml`)

The keys and defaults below go into the schema file. Give each key its type,
its range or choices (as the comments say), a label, help text and a group.
Each `[keys]` line becomes a `[[command]]` with that default chord. Several
chords are written `A|B`, and `""` unbinds a standard command.

```toml
schema = 1
[clock]
page = "world"            # world | alarms | timers | stopwatch
seconds = false           # world clocks show seconds
format = "locale"         # locale | 24h | 12h
sound = "/usr/share/sounds/freedesktop/stereo/alarm-clock-elapsed.oga"
ring_minutes = 5
snooze_minutes = 10
wake_system = false       # WakeSystem= on alarm timers
[keys]
# "page.world"="Ctrl+1" "page.alarms"="Ctrl+2" "page.timers"="Ctrl+3" "page.stopwatch"="Ctrl+4"
# new="Ctrl+N" delete="Delete" start_stop="Space" lap="l" reset="Ctrl+R"
```

## Data, state, errors

- Ids are random u64 hex (getrandom). Unit names only contain the id.
- Times: `jiff` with the system tz database; alarms are local wall-clock
  (follow DST, like systemd `OnCalendar` local time).
- `systemctl --user` unavailable (no user manager) → Alarms/Timers pages
  show a banner explaining that alarms need a systemd user session;
  stopwatch and world still work.
- `pw-play` missing → notification only, status note.

## Dependencies

Crates: `jiff`, `getrandom`. Tools: `systemctl`, `systemd-run` (systemd),
`pw-play` (pipewire). Arch `depends`: base set + `systemd`, `pipewire`,
`sound-theme-freedesktop`, `tzdata`.

## Packaging and catalog

Desktop file `Exec=rot-clock`, `Categories=Utility;Clock;`. Append
`"rot-clock"` to `rot-apps`. Uninstall note in USAGE: alarms live in
`~/.config/systemd/user/rot-alarm-*` (owned by the user, removed by the
app when deleted).

## Build order and commits

1. Zones, world page, ticking, config. Commit "rot-clock: world clocks".
2. Stopwatch and timers (in-app first), then transient units + ring
   mode. Commit "rot-clock: timers, stopwatch, ringing".
3. Alarms with unit files, reconcile, snooze. Unit-file text tests.
   Commit "rot-clock: alarms".
4. Packaging, catalog, ARCHITECTURE. Commit "rot-clock: package".
