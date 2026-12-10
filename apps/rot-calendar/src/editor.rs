use std::cell::RefCell;
use std::rc::Rc;

use jiff::civil::{Date, DateTime, Time, Weekday};
use rot_core::locale::{self, CivilDate};
use rot_ui::{
    Align, ButtonRole, Checkbox, Clock, ComboBox, Container, DateEdit, DialogButton, DialogLogic,
    DialogSpec, DialogWidth, Event, Finish, Id, Label, Layout, LogicOut, Space, SpinBox, Switch,
    TextArea, TextInput, TimeEdit, Tone, Ui, WidgetId,
};

use crate::model::{Choice, Ends, Form, REMINDERS, Repeat, Status};

pub const CANCEL: u32 = 0;
pub const SAVE: u32 = 1;
pub const DELETE: u32 = 2;

pub type Out = Rc<RefCell<Option<Form>>>;

struct Ids {
    summary: Id<TextInput>,
    calendar: Id<ComboBox>,
    all_day: Id<Switch>,
    start_date: Id<DateEdit>,
    start_time: Id<TimeEdit>,
    end_date: Id<DateEdit>,
    end_time: Id<TimeEdit>,
    zone: Id<ComboBox>,
    repeat: Id<ComboBox>,
    interval: Id<SpinBox>,
    days: Vec<Id<Checkbox>>,
    ends: Id<ComboBox>,
    count: Id<SpinBox>,
    until: Id<DateEdit>,
    first: Id<ComboBox>,
    second: Id<ComboBox>,
    status: Id<ComboBox>,
    location: Id<TextInput>,
    notes: Id<TextArea>,
    error: Id<Label>,
}

pub struct Editor {
    base: Form,
    calendars: Vec<String>,
    zones: Vec<String>,
    clock: Clock,
    first_weekday: Weekday,
    ids: Option<Ids>,
    out: Out,
}

fn civil(d: Date) -> CivilDate {
    CivilDate::from(d)
}

fn time_of(h: u8, m: u8) -> Time {
    Time::new(
        i8::try_from(h).unwrap_or(0),
        i8::try_from(m).unwrap_or(0),
        0,
        0,
    )
    .unwrap_or(Time::midnight())
}

pub fn zone_names(current: &str) -> Vec<String> {
    let mut names: Vec<String> = jiff::tz::db()
        .available()
        .map(|n| n.as_str().to_owned())
        .collect();
    names.sort();
    if !current.is_empty() && !names.iter().any(|n| n == current) {
        names.insert(0, current.to_owned());
    }
    names
}

const ENDS: [&str; 3] = ["Never", "After a number of times", "On a date"];

pub fn dialog(
    title: &str,
    form: Form,
    calendars: Vec<String>,
    clock: Clock,
    first_weekday: Weekday,
    deletable: bool,
    out: &Out,
) -> DialogSpec {
    let zones = zone_names(&form.tzid);
    let logic = Editor {
        base: form,
        calendars,
        zones,
        clock,
        first_weekday,
        ids: None,
        out: out.clone(),
    };
    let mut spec = DialogSpec::with_logic(title, Box::new(logic))
        .width(DialogWidth::Wide)
        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel));
    if deletable {
        spec =
            spec.button(DialogButton::new(DELETE, "Delete", ButtonRole::Secondary).destructive());
    }
    spec.button(DialogButton::new(SAVE, "Save", ButtonRole::Primary))
}

impl DialogLogic for Editor {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<rot_ui::Button>>) {
        let m = ui.theme().metrics;
        let f = &self.base;
        let grid = ui.add(
            body,
            Container::new(),
            Layout::grid(2).gap(Space::Sm).align(Align::Center),
        );
        let label = |ui: &mut Ui, t: &str| {
            ui.add(grid, Label::new(t), Layout::default().width(m.form_label_w));
        };
        label(ui, "Title");
        let summary = ui.add(
            grid,
            TextInput::new().with_value(f.summary.clone()),
            Layout::default().grow(1.0),
        );
        label(ui, "Calendar");
        let calendar = ui.add(
            grid,
            ComboBox::new(self.calendars.clone(), Some(f.calendar)),
            Layout::default().align_self(Align::Start),
        );
        label(ui, "All day");
        let all_day = ui.add(
            grid,
            Switch::new("All day", f.all_day),
            Layout::default().align_self(Align::Start),
        );
        label(ui, "Starts");
        let srow = ui.add(grid, Container::new(), Layout::row().gap(Space::Sm));
        let start_date = ui.add(
            srow,
            DateEdit::new(civil(f.start.date())),
            Layout::default(),
        );
        let start_time = ui.add(
            srow,
            TimeEdit::new(
                f.start.hour().unsigned_abs(),
                f.start.minute().unsigned_abs(),
            )
            .clock(self.clock),
            Layout::default(),
        );
        label(ui, "Ends");
        let erow = ui.add(grid, Container::new(), Layout::row().gap(Space::Sm));
        let end_date = ui.add(erow, DateEdit::new(civil(f.end.date())), Layout::default());
        let end_time = ui.add(
            erow,
            TimeEdit::new(f.end.hour().unsigned_abs(), f.end.minute().unsigned_abs())
                .clock(self.clock),
            Layout::default(),
        );
        label(ui, "Time zone");
        let zone_at = self.zones.iter().position(|z| *z == f.tzid);
        let zone = ui.add(
            grid,
            ComboBox::new(self.zones.clone(), zone_at),
            Layout::default().align_self(Align::Start),
        );
        label(ui, "Repeat");
        let repeat_at = Choice::ALL.iter().position(|c| *c == f.repeat.choice);
        let repeat = ui.add(
            grid,
            ComboBox::new(Choice::ALL.map(Choice::label), repeat_at),
            Layout::default().align_self(Align::Start),
        );
        label(ui, "Every");
        let irow = ui.add(grid, Container::new(), Layout::row().gap(Space::Sm));
        let interval = ui.add(
            irow,
            SpinBox::new(1.0, 999.0, f64::from(f.repeat.interval)).step(1.0),
            Layout::default(),
        );
        label(ui, "On");
        let drow = ui.add(grid, Container::new(), Layout::row().gap(Space::Sm));
        let mut days = Vec::new();
        for i in 0..7 {
            let w = locale::Weekday::from_index(
                i64::from(self.first_weekday.to_monday_zero_offset()) + i,
            );
            let jw = Weekday::from(w);
            days.push(ui.add(
                drow,
                Checkbox::new(locale::weekday_name(w, true), f.repeat.days.contains(&jw)),
                Layout::default(),
            ));
        }
        label(ui, "Ends");
        let nrow = ui.add(grid, Container::new(), Layout::row().gap(Space::Sm));
        let ends_at = match f.repeat.ends {
            Ends::Never => 0,
            Ends::After(_) => 1,
            Ends::On(_) => 2,
        };
        let ends = ui.add(nrow, ComboBox::new(ENDS, Some(ends_at)), Layout::default());
        let count = ui.add(
            nrow,
            SpinBox::new(
                1.0,
                9999.0,
                match f.repeat.ends {
                    Ends::After(n) => f64::from(n),
                    _ => 10.0,
                },
            )
            .step(1.0),
            Layout::default(),
        );
        let until_date = match f.repeat.ends {
            Ends::On(d) => d,
            _ => f.start.date(),
        };
        let until = ui.add(nrow, DateEdit::new(civil(until_date)), Layout::default());
        let preset = |secs: Option<&i64>| {
            secs.and_then(|s| REMINDERS.iter().position(|(v, _)| v == s))
                .map_or(0, |i| i + 1)
        };
        let names: Vec<&str> = std::iter::once("No reminder")
            .chain(REMINDERS.iter().map(|(_, n)| *n))
            .collect();
        label(ui, "Reminder");
        let first = ui.add(
            grid,
            ComboBox::new(names.clone(), Some(preset(f.reminders.first()))),
            Layout::default().align_self(Align::Start),
        );
        label(ui, "Second reminder");
        let second = ui.add(
            grid,
            ComboBox::new(names, Some(preset(f.reminders.get(1)))),
            Layout::default().align_self(Align::Start),
        );
        label(ui, "Status");
        let status_at = Status::ALL.iter().position(|s| *s == f.status);
        let status = ui.add(
            grid,
            ComboBox::new(Status::ALL.map(Status::label), status_at),
            Layout::default().align_self(Align::Start),
        );
        label(ui, "Location");
        let location = ui.add(
            grid,
            TextInput::new().with_value(f.location.clone()),
            Layout::default().grow(1.0),
        );
        label(ui, "Notes");
        let mut area = TextArea::new().wrap(true).label("Notes");
        area.set_text(&f.description);
        let notes = ui.add(
            grid,
            area,
            Layout::default().grow(1.0).height(m.control_h * 4.0),
        );
        let error = ui.add(
            body,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        ui.set_focus(Some(summary.id()));
        self.ids = Some(Ids {
            summary,
            calendar,
            all_day,
            start_date,
            start_time,
            end_date,
            end_time,
            zone,
            repeat,
            interval,
            days,
            ends,
            count,
            until,
            first,
            second,
            status,
            location,
            notes,
            error,
        });
        self.sync(ui);
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        if matches!(e, Event::SelectionChanged(..) | Event::Toggled(..)) {
            self.sync(ui);
        }
        LogicOut::Pass
    }

    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish {
        if button != SAVE {
            return Finish::Close(Vec::new());
        }
        match self.read(ui) {
            Ok(form) => {
                *self.out.borrow_mut() = Some(form);
                Finish::Close(Vec::new())
            }
            Err(msg) => {
                if let Some(ids) = &self.ids {
                    ui.update(ids.error, |l| l.set_text(msg));
                    ui.set_hidden(ids.error, false);
                }
                Finish::Stay
            }
        }
    }
}

impl Editor {
    fn sync(&self, ui: &mut Ui) {
        let Some(ids) = &self.ids else { return };
        let all_day = ui.get(ids.all_day).is_some_and(Switch::value);
        let choice = ui
            .get(ids.repeat)
            .and_then(ComboBox::value)
            .and_then(|i| Choice::ALL.get(i).copied())
            .unwrap_or(Choice::Never);
        let ends = ui.get(ids.ends).and_then(ComboBox::value).unwrap_or(0);
        let repeating = !matches!(choice, Choice::Never | Choice::Custom);
        ui.set_disabled(ids.start_time, all_day);
        ui.set_disabled(ids.end_time, all_day);
        ui.set_disabled(ids.zone, all_day);
        ui.set_disabled(ids.interval, !repeating || choice == Choice::Weekdays);
        for d in &ids.days {
            ui.set_disabled(*d, choice != Choice::Weekly);
        }
        ui.set_disabled(ids.ends, !repeating);
        ui.set_disabled(ids.count, !repeating || ends != 1);
        ui.set_disabled(ids.until, !repeating || ends != 2);
    }

    fn read(&self, ui: &Ui) -> Result<Form, String> {
        let ids = self.ids.as_ref().ok_or("The editor is not ready.")?;
        let date =
            |d: Option<&DateEdit>| d.map_or(Date::constant(1970, 1, 1), |d| Date::from(d.value()));
        let time = |t: Option<&TimeEdit>| {
            t.map_or(Time::midnight(), |t| {
                let (h, m, _) = t.value();
                time_of(h, m)
            })
        };
        let all_day = ui.get(ids.all_day).is_some_and(Switch::value);
        let start =
            DateTime::from_parts(date(ui.get(ids.start_date)), time(ui.get(ids.start_time)));
        let end = DateTime::from_parts(date(ui.get(ids.end_date)), time(ui.get(ids.end_time)));
        let (start, end) = if all_day {
            (
                crate::model::midnight(start.date()),
                crate::model::midnight(end.date()),
            )
        } else {
            (start, end)
        };
        if end < start {
            return Err("The event ends before it starts.".into());
        }
        let choice = ui
            .get(ids.repeat)
            .and_then(ComboBox::value)
            .and_then(|i| Choice::ALL.get(i).copied())
            .unwrap_or(Choice::Never);
        let ends = match ui.get(ids.ends).and_then(ComboBox::value) {
            Some(1) => Ends::After(
                ui.get(ids.count)
                    .map_or(1, |s| rot_base::round_step(s.value(), 1.0) as u32),
            ),
            Some(2) => Ends::On(date(ui.get(ids.until))),
            _ => Ends::Never,
        };
        if let Ends::On(d) = ends
            && choice != Choice::Never
            && d < start.date()
        {
            return Err("The repeat ends before the event starts.".into());
        }
        let days: Vec<Weekday> = ids
            .days
            .iter()
            .enumerate()
            .filter(|(_, id)| ui.get(**id).is_some_and(Checkbox::value))
            .map(|(i, _)| {
                Weekday::from(locale::Weekday::from_index(
                    i64::from(self.first_weekday.to_monday_zero_offset()) + i as i64,
                ))
            })
            .collect();
        let repeat = Repeat {
            choice,
            interval: ui
                .get(ids.interval)
                .map_or(1, |s| rot_base::round_step(s.value(), 1.0) as u32),
            days,
            ends,
            custom: self.base.repeat.custom.clone(),
        };
        let reminders: Vec<i64> = [ids.first, ids.second]
            .iter()
            .filter_map(|id| ui.get(*id).and_then(ComboBox::value))
            .filter(|i| *i > 0)
            .filter_map(|i| REMINDERS.get(i - 1).map(|(s, _)| *s))
            .fold(Vec::new(), |mut v, s| {
                if !v.contains(&s) {
                    v.push(s);
                }
                v
            });
        Ok(Form {
            summary: ui
                .get(ids.summary)
                .map_or_else(String::new, |t| t.value().trim().to_owned()),
            location: ui
                .get(ids.location)
                .map_or_else(String::new, |t| t.value().trim().to_owned()),
            description: ui.get(ids.notes).map_or_else(String::new, TextArea::text),
            all_day,
            start,
            end,
            tzid: ui
                .get(ids.zone)
                .and_then(ComboBox::value_text)
                .map_or_else(|| self.base.tzid.clone(), str::to_owned),
            status: ui
                .get(ids.status)
                .and_then(ComboBox::value)
                .and_then(|i| Status::ALL.get(i).copied())
                .unwrap_or(Status::Confirmed),
            repeat,
            reminders,
            calendar: ui
                .get(ids.calendar)
                .and_then(ComboBox::value)
                .unwrap_or(self.base.calendar),
        })
    }
}
