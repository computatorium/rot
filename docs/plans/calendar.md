# Rot Calendar (`apps/rot-calendar`)

Calendars stored as vdirs (one `.ics` per item), synced with CalDAV and
ICS subscriptions by `vdirsyncer`. Parity: GNOME Calendar / Merkuro
(events). Uses: `SplitPane`, `TextArea` (notes), `Canvas` (week/day grid), `DateGrid`,
`DateEdit`/`TimeEdit`, `ColorButton`, `FileDialog`; `rot_core::{watch,
locale, recur, ical}` (`recur` and `ical` are built by this package),
`rot_desktop::{notify, launch::open_uri, secrets}`.

## Features

- Views: Month (`DateGrid`, full mode with event chips, "+3 more"),
  Week and Day (`Canvas`: all-day strip, hour grid, overlapping events
  laid out in columns, now-line), Agenda (`Table` of upcoming events,
  grouped by day). Mini month (compact `DateGrid`) in the sidebar;
  Today (Ctrl+T), previous/next (PageUp/PageDown, Alt+Left/Right),
  Go to date (Ctrl+G, `DateEdit` dialog). Week numbers (ISO) optional.
- Calendars: sidebar list with colour swatch and visibility `Checkbox`;
  New local calendar (name, `ColorButton`), rename, recolour, delete
  (confirm naming the event count), merge none (out of scope).
- Events: create by double click / drag in week/day view / Ctrl+N;
  editor dialog: title, location (URL → clickable via `rot_desktop::launch::open_uri`), all-day
  `Switch`, start/end (`DateEdit` + `TimeEdit`), time zone (`ComboBox`
  with search; default local), calendar, repeat (none, daily, weekdays,
  weekly on chosen days, monthly by date or by "2nd Tuesday", yearly;
  ends never/after N/on date), reminders (list of offsets: at start, 5,
  10, 15, 30 min, 1 h, 1 d, custom), notes (`TextArea`, plain), status
  (confirmed/tentative/cancelled). Move/resize by dragging in week/day
  views (snapped to 15 min); Delete with confirm.
- Recurring edits ask "This event / This and following / All events":
  this = override instance (RECURRENCE-ID) or EXDATE on delete;
  following = split series (UNTIL on the old, new series from here).
- Search (Ctrl+F): `SearchField` over summary/location/description; results
  in the Agenda table.
- Import `.ics` (File › Import, or `rot-calendar FILE.ics` / open-with):
  preview list, choose target calendar, duplicates by UID skipped and
  counted. Export a calendar to one `.ics`.
- Accounts (Calendar › Accounts): add CalDAV (URL, user, password) or ICS
  subscription (URL, read-only). The app writes a managed section into
  `~/.config/vdirsyncer/config` between `# BEGIN rot-calendar` / `# END
  rot-calendar` markers (never touching the user's own sections), stores
  the password with `rot_desktop::secrets` (attributes `{service: "rot-calendar", account:
  <id>}`) and references it as `password.fetch = ["command",
  "/usr/bin/rot-calendar", "--password", "<id>"]`. That mode prints the
  secret from `rot_desktop::secrets` to stdout and exits, so there is one
  Secret Service client and no libsecret;
  then runs `vdirsyncer discover <pair>` (answering prompts via stdin
  "y"), `vdirsyncer metasync`, `vdirsyncer sync`. Sync now = F5; periodic
  sync = `vdirsyncer.timer` (shipped by Arch), enabled with `systemctl
  --user enable --now vdirsyncer.timer` when the first account is added
  (status bar says so). Sync output errors are shown line by line in a
  dialog. Remove account: removes its section, password and local vdirs
  after confirm.
- Reminders with the window closed: `rot-calendar --reminders` mode runs
  as the packaged user unit `rot-calendar-reminders.service`
  (WantedBy=graphical-session.target), enabled by the app when the first
  event with a reminder is saved (`calendar.reminders = true`); it indexes
  VALARMs of the next 48 h, and waits for the next one or for a
  `rot_core::watch` event, whichever comes first (`Watcher::wait_until`, no
  sleeping; it re-indexes on watch events), and sends `rot_desktop::notify` with actions Open / Snooze 5
  min / Dismiss.
- Tasks (VTODO) are the `calendar-tasks` gap; birthdays from contacts are
  the `calendar-contacts` gap.

## Crate layout

```
src/main.rs       argv: [FILE.ics] | --reminders | --help
src/config.rs     SCHEMA (data/calendar.schema.toml), semantics()
src/store.rs      vdir store under ~/.local/share/rot/calendars/<calendar>/ (+ `displayname`, `color`
                  files per vdir spec); load all on a worker; write item = atomic write of <uid>.ics
(rot-core) ical.rs   RFC 5545 content lines (unfolding, escaping, parameters), VCALENDAR/VEVENT/
                     VALARM/VTIMEZONE components, typed values on jiff; serialize round-trips
                     unknown properties untouched
(rot-core) recur.rs  RRULE/RDATE/EXDATE expansion for a range on jiff (FREQ, INTERVAL, COUNT, UNTIL,
                     BYxxx, WKST); Clock's alarm repeats become `FREQ=WEEKLY;BYDAY=..` on it
src/recur.rs      the app's use of rot_core::recur for its index,
                  overrides by RECURRENCE-ID; converts to jiff at its boundary
src/index.rs      Occurrence index by day for the visible range (rebuilt on store change)
src/sync.rs       vdirsyncer config section (pure text, tested), discover/sync via Cmd
src/reminders.rs  --reminders loop
src/app.rs        Calendar: views, sidebar, dialogs
src/views/{month,week,agenda}.rs  week/day = CanvasDelegate
src/editor.rs     event editor dialog
```

## Widgets

Root column: `MenuBar` · `Toolbar` (today, prev, next, title `Label`
"December 2026", view `RadioGroup` horizontal [Day, Week, Month, Agenda],
new, search) · `SplitPane`(sidebar column(compact `DateGrid`, calendars
`List`/`Table` with `ColorButton`s) | view stack) · `StatusBar` (sync state).

## Configuration (`data/calendar.schema.toml`)

The keys and defaults below go into the schema file. Give each key its type,
its range or choices (as the comments say), a label, help text and a group.
Each `[keys]` line becomes a `[[command]]` with that default chord. Several
chords are written `A|B`, and `""` unbinds a standard command.

```toml
schema = 1
[calendar]
view = "month"            # day | week | month | agenda
week_numbers = false
first_weekday = "locale"  # locale | monday | sunday | saturday
day_start = 8             # first hour scrolled into view in week/day (0..=23)
default_duration_min = 60
default_reminder_min = 15 # -1 = none
reminders = true          # run rot-calendar-reminders.service
agenda_days = 30
[keys]
# new_event="Ctrl+N" today="Ctrl+T" goto="Ctrl+G" next="PageDown|Alt+Right" previous="PageUp|Alt+Left"
# "view.day"="Ctrl+1" "view.week"="Ctrl+2" "view.month"="Ctrl+3" "view.agenda"="Ctrl+4"
# delete="Delete" import="Ctrl+I" accounts=""   (refresh F5 = sync now)
```

## Data, state, errors

- Source of truth: the vdir files (shared with vdirsyncer, khal and any
  vdir tool). Writes keep unknown properties (round-trip the parsed
  component, edit only changed properties).
- Index is rebuilt on a worker after `rot_core::watch` batches; UI shows the old
  index until the new one arrives.
- Errors: unparsable `.ics` → skipped, counted in the status bar with a
  "Show problems" dialog listing file: error; vdirsyncer missing → the
  Accounts dialog explains and offers nothing else; sync conflicts are
  resolved by vdirsyncer's `conflict_resolution = "a wins"` (remote
  wins), documented in the managed section.

## Dependencies

Crates: `jiff`, `getrandom` (UIDs); iCalendar and recurrence are rot-core's
(no chrono anywhere, by the workspace rule). Tools: `vdirsyncer`,
`systemctl`. Arch `depends`: base set + `systemd`, `tzdata`;
`optdepends`: `vdirsyncer: CalDAV and ICS subscriptions`, `gnome-keyring:
Secret Service provider`.

## Packaging and catalog

Install `apps/rot-calendar/data/rot-calendar-reminders.service` to
`/usr/lib/systemd/user/`. Desktop file `Exec=rot-calendar %F`,
`Categories=Office;Calendar;`, `MimeType=text/calendar;`. Default for
`text/calendar` in `rot-mimeapps.list`. Append `"rot-calendar"` to `rot-apps`.

## Build order and commits

1. Store, ical model, recurrence expansion, index; tests on rrule
   overrides and round-trip. Commit "rot-calendar: vdir store and recurrence".
2. Month + agenda views, sidebar calendars, event editor, delete,
   recurring edit choices. Commit "rot-calendar: views and editing".
3. Week/day Canvas view with drag create/move/resize. Commit "rot-calendar: week and day".
4. Import/export, search, accounts + vdirsyncer, reminders service.
   Commit "rot-calendar: sync, import, reminders".
5. Packaging, catalog, ARCHITECTURE. Commit "rot-calendar: package".
