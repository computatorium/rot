//! Alarms: a table sorted by the next ring, and the edit dialog.

use jiff::Zoned;
use rot_ui::{
    Align, ButtonRole, Cell, Checkbox, Column, Container, DialogBody, DialogButton, DialogResult,
    DialogSpec, Id, Label, Layout, Menu, MenuItem, SidebarStack, Space, SpinBox, Switch, Table,
    TableModel, TextInput, TimeEdit, Tone, Ui,
};

use super::{Ctx, key_of, page};
use crate::config::TimeFormat;
use crate::moment::clock_text;
use crate::recur;
use crate::state::{Alarm, Day, State, clean_label};

pub struct AlarmRow {
    id: String,
    key: u64,
    time: String,
    repeat: String,
    label: String,
    next: String,
    enabled: bool,
    sort: (u8, i64, u32),
}

#[derive(Default)]
pub struct AlarmModel {
    rows: Vec<AlarmRow>,
}

impl TableModel for AlarmModel {
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.rows.get(row).map_or(0, |r| r.key)
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(r) = self.rows.get(row) else {
            return Cell::text("");
        };
        let c = match column {
            0 => Cell::number(&r.time),
            1 => Cell::text(&r.repeat),
            2 => Cell::text(&r.label),
            3 => Cell::text(&r.next),
            _ if r.enabled => Cell::text("On"),
            _ => Cell::text("Off"),
        };
        if r.enabled { c } else { c.tone(Tone::Muted) }
    }
}

/// The rows of the table in the order shown: alarms that will ring, soonest
/// first; then the ones that cannot (missed); then the ones turned off, by
/// time of day.
pub fn rows(alarms: &[Alarm], now: &Zoned, fmt: TimeFormat) -> Vec<AlarmRow> {
    let mut out: Vec<AlarmRow> = alarms
        .iter()
        .map(|a| {
            let next = recur::next_ring(a, now).filter(|_| a.enabled);
            let (next_text, sort) = match (&next, a.enabled) {
                (Some(z), _) => (
                    recur::until_text(z.timestamp().as_second() - now.timestamp().as_second()),
                    (0, z.timestamp().as_second(), 0),
                ),
                (None, true) => (
                    "Missed".to_owned(),
                    (1, 0, u32::from(a.hour) * 60 + u32::from(a.minute)),
                ),
                (None, false) => (
                    String::new(),
                    (2, 0, u32::from(a.hour) * 60 + u32::from(a.minute)),
                ),
            };
            AlarmRow {
                id: a.id.clone(),
                key: key_of(&a.id),
                time: clock_text(a.hour, a.minute, 0, fmt, false),
                repeat: recur::repeat_text(&a.days),
                label: a.label.clone(),
                next: next_text,
                enabled: a.enabled,
                sort,
            }
        })
        .collect();
    out.sort_by_key(|r| r.sort);
    out
}

pub struct AlarmsPage {
    note: Id<Label>,
    table: Id<Table<AlarmModel>>,
}

impl AlarmsPage {
    pub fn build(ui: &mut Ui, stack: Id<SidebarStack>) -> AlarmsPage {
        let p = page(ui, stack);
        let note = ui.add(
            p,
            Label::new("").tone(Tone::Warning).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(note, true);
        let menu = Menu::new(vec![
            MenuItem::new("&Edit…", "edit"),
            MenuItem::new("Turn on or &off", "toggle"),
            MenuItem::separator(),
            MenuItem::new("&Delete…", "delete"),
        ]);
        let table = ui.add(
            p,
            Table::new(
                vec![
                    Column::new("Time").width(120.0).numeric(true),
                    Column::new("Repeat").width(160.0),
                    Column::new("Label").width(260.0),
                    Column::new("Next ring").width(160.0),
                    Column::new("State").width(80.0),
                ],
                AlarmModel::default(),
            )
            .with_context_menu(menu),
            Layout::default().grow(1.0),
        );
        AlarmsPage { note, table }
    }

    pub fn table(&self) -> Id<Table<AlarmModel>> {
        self.table
    }

    pub fn refresh(&self, ui: &mut Ui, cx: &Ctx<'_>) {
        let now = cx.now.to_zoned(cx.local.clone());
        let rows = rows(&cx.state.alarms, &now, cx.cfg.time_format());
        if let Some(t) = ui.get_mut(self.table) {
            t.update(|m| m.rows = rows);
        }
        let hidden = cx.systemd;
        ui.set_hidden(self.note, hidden);
        ui.update(self.note, |l| {
            l.set_text(
                "Alarms need a systemd user session, and none answers. Alarms are saved but will not ring until you log in through a session that runs systemd --user.",
            )
        });
    }

    /// The id of the alarm under the cursor.
    pub fn selected(&self, ui: &Ui) -> Option<String> {
        let t = ui.get(self.table)?;
        let key = t.cursor_key()?;
        t.model()
            .rows
            .iter()
            .find(|r| r.key == key)
            .map(|r| r.id.clone())
    }

    /// The id of the alarm with this table key.
    pub fn id_of_key(&self, ui: &Ui, key: u64) -> Option<String> {
        ui.get(self.table)?
            .model()
            .rows
            .iter()
            .find(|r| r.key == key)
            .map(|r| r.id.clone())
    }
}

/// The next ring as the status bar says it: `Gym in 7 h 12 min`.
pub fn next_summary(state: &State, now: &Zoned) -> String {
    state
        .alarms
        .iter()
        .filter(|a| a.enabled)
        .filter_map(|a| recur::next_ring(a, now).map(|z| (z, a)))
        .min_by_key(|(z, _)| z.timestamp())
        .map_or_else(
            || "No alarm is on".to_owned(),
            |(z, a)| {
                format!(
                    "Next: {} {}",
                    a.title(),
                    recur::until_text(z.timestamp().as_second() - now.timestamp().as_second())
                )
            },
        )
}

/// The alarm after the on/off switch was pressed. A one-shot alarm turned
/// on again rings at the next such time.
pub fn toggled(a: &Alarm, now: &Zoned) -> Alarm {
    let mut t = a.clone();
    t.enabled = !a.enabled;
    if t.enabled && t.days.is_empty() {
        t.date = Some(recur::once_date(t.hour, t.minute, now).to_string());
    }
    t
}

// ── the edit dialog ─────────────────────────────────────────────────────────

pub const SAVE: u32 = 1;
pub const CANCEL: u32 = 0;

const TIME: &str = "time";
const LABEL: &str = "label";
const SNOOZE: &str = "snooze";
const RING: &str = "ring";
const ENABLED: &str = "enabled";

fn day_key(i: usize) -> String {
    format!("d{i}")
}

pub fn edit_dialog(a: &Alarm, fmt: TimeFormat, adding: bool, width: f32) -> DialogSpec {
    let a = a.clone();
    DialogSpec::new(
        if adding { "New alarm" } else { "Edit alarm" },
        DialogBody::Custom(Box::new(move |ui, body| {
            let label_w = ui.theme().metrics.form_label_w;
            let grid = ui.add(
                body,
                Container::new(),
                Layout::grid(2).gap(Space::Sm).align(Align::Center),
            );
            let row = |ui: &mut Ui, text: &str| {
                ui.add(grid, Label::new(text), Layout::default().width(label_w));
            };
            row(ui, "Time");
            let time = ui.add(
                grid,
                TimeEdit::new(a.hour, a.minute).clock(fmt.widget()),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(time, TIME);
            row(ui, "Repeat");
            let days = ui.add(grid, Container::new(), Layout::row().gap(Space::Sm));
            for d in Day::ALL {
                let c = ui.add(
                    days,
                    Checkbox::new(recur::day_name(d, true), a.days.contains(&d)),
                    Layout::default(),
                );
                ui.set_name(c, day_key(d.index()));
            }
            row(ui, "Label");
            let label = ui.add(
                grid,
                TextInput::new()
                    .with_value(a.label.clone())
                    .placeholder("Alarm"),
                Layout::default().grow(1.0),
            );
            ui.set_name(label, LABEL);
            row(ui, "Snooze");
            let snooze = ui.add(
                grid,
                SpinBox::new(1.0, 60.0, f64::from(a.snooze_minutes))
                    .step(1.0)
                    .suffix(" min"),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(snooze, SNOOZE);
            row(ui, "Ring for");
            let ring = ui.add(
                grid,
                SpinBox::new(1.0, 60.0, f64::from(a.ring_minutes))
                    .step(1.0)
                    .suffix(" min"),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(ring, RING);
            row(ui, "Alarm");
            let on = ui.add(grid, Switch::new("On", a.enabled), Layout::default());
            ui.set_name(on, ENABLED);
            ui.set_focus(Some(time.id()));
        })),
    )
    .width(width)
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(
        SAVE,
        if adding { "Add alarm" } else { "Save alarm" },
        ButtonRole::Primary,
    ))
}

/// The alarm the dialog describes, built on `base` (its id stays).
pub fn alarm_from(r: &DialogResult, base: &Alarm, now: &Zoned) -> Result<Alarm, String> {
    let (h, m) = r
        .text(TIME)
        .and_then(|t| {
            let mut p = t.split(':').map(|n| n.parse::<u8>().ok());
            Some((p.next()??, p.next()??))
        })
        .filter(|(h, m)| *h < 24 && *m < 60)
        .ok_or("Cannot read the time. Enter hours and minutes.")?;
    let days: Vec<Day> = Day::ALL
        .into_iter()
        .filter(|d| r.bool(&day_key(d.index())) == Some(true))
        .collect();
    let minutes = |key: &str, default: u32| {
        r.number(key)
            .map_or(default, |n| n.round().clamp(1.0, 60.0) as u32)
    };
    let mut a = Alarm {
        id: base.id.clone(),
        hour: h,
        minute: m,
        date: None,
        label: clean_label(r.text(LABEL).unwrap_or_default()),
        snooze_minutes: minutes(SNOOZE, base.snooze_minutes),
        ring_minutes: minutes(RING, base.ring_minutes),
        enabled: r.bool(ENABLED).unwrap_or(true),
        days,
    };
    if a.days.is_empty() {
        a.date = Some(recur::once_date(h, m, now).to_string());
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;
    use jiff::tz::TimeZone;
    use rot_ui::Value;

    fn utc(d: i8, h: i8, m: i8) -> Zoned {
        date(2026, 12, d)
            .at(h, m, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap()
    }

    fn alarm(id: &str, h: u8, m: u8, enabled: bool) -> Alarm {
        Alarm {
            id: id.into(),
            hour: h,
            minute: m,
            days: Day::ALL.to_vec(),
            enabled,
            ..Alarm::default()
        }
    }

    #[test]
    fn rows_are_sorted_by_the_next_ring() {
        let now = utc(9, 12, 0);
        let alarms = [
            alarm("off", 5, 0, false),
            alarm("late", 23, 0, true),
            alarm("soon", 13, 5, true),
            alarm("early", 7, 0, true),
        ];
        let r = rows(&alarms, &now, TimeFormat::H24);
        let ids: Vec<&str> = r.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["soon", "late", "early", "off"]);
        assert_eq!(r[0].next, "in 1 h 5 min");
        assert_eq!(r[3].next, "");
        assert_eq!(r[0].time, "13:05");
        assert_eq!(r[0].repeat, "Every day");
    }

    #[test]
    fn a_missed_one_shot_alarm_says_so() {
        let mut a = alarm("a", 6, 0, true);
        a.days.clear();
        a.date = Some("2026-12-09".into());
        let r = rows(&[a], &utc(9, 12, 0), TimeFormat::H24);
        assert_eq!(r[0].next, "Missed");
    }

    #[test]
    fn the_summary_names_the_soonest_alarm() {
        let mut s = State::default();
        assert_eq!(next_summary(&s, &utc(9, 12, 0)), "No alarm is on");
        let mut a = alarm("a", 13, 0, true);
        a.label = "Stand-up".into();
        s.alarms = vec![alarm("b", 20, 0, true), a, alarm("c", 12, 30, false)];
        assert_eq!(next_summary(&s, &utc(9, 12, 0)), "Next: Stand-up in 1 h");
    }

    #[test]
    fn turning_a_one_shot_alarm_on_picks_its_next_day() {
        let mut a = alarm("a", 6, 0, false);
        a.days.clear();
        a.date = Some("2026-12-01".into());
        let on = toggled(&a, &utc(9, 12, 0));
        assert!(on.enabled);
        assert_eq!(on.date.as_deref(), Some("2026-12-10"));
        assert!(!toggled(&on, &utc(9, 12, 0)).enabled);
        // A repeating alarm has no date.
        assert_eq!(toggled(&alarm("b", 6, 0, false), &utc(9, 12, 0)).date, None);
    }

    fn result(values: &[(&str, Value)]) -> DialogResult {
        let mut r = DialogResult::new(Some(SAVE));
        r.values = values
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        r
    }

    #[test]
    fn the_dialog_result_becomes_an_alarm() {
        let base = Alarm {
            id: "0a".into(),
            ..Alarm::default()
        };
        let r = result(&[
            (TIME, Value::Text("06:45:00".into())),
            ("d0", Value::Bool(true)),
            ("d1", Value::Bool(false)),
            ("d4", Value::Bool(true)),
            (LABEL, Value::Text("  Gym \n day ".into())),
            (SNOOZE, Value::Number(5.0)),
            (RING, Value::Number(99.0)),
            (ENABLED, Value::Bool(true)),
        ]);
        let a = alarm_from(&r, &base, &utc(9, 12, 0)).unwrap();
        assert_eq!((a.id.as_str(), a.hour, a.minute), ("0a", 6, 45));
        assert_eq!(a.days, [Day::Mon, Day::Fri]);
        assert_eq!(a.label, "Gym day");
        assert_eq!((a.snooze_minutes, a.ring_minutes), (5, 60));
        assert!(a.enabled);
        assert_eq!(a.date, None);
    }

    #[test]
    fn no_days_means_once_on_the_next_such_time() {
        let base = Alarm {
            id: "0a".into(),
            ..Alarm::default()
        };
        let r = result(&[(TIME, Value::Text("06:45:00".into()))]);
        let a = alarm_from(&r, &base, &utc(9, 12, 0)).unwrap();
        assert!(a.days.is_empty());
        assert_eq!(a.date.as_deref(), Some("2026-12-10"));
        assert!(alarm_from(&result(&[]), &base, &utc(9, 12, 0)).is_err());
        assert!(
            alarm_from(
                &result(&[(TIME, Value::Text("25:00:00".into()))]),
                &base,
                &utc(9, 12, 0)
            )
            .is_err()
        );
    }
}
