use std::path::PathBuf;

use jiff::civil::Date;
use rot_core::ical::{Component, Prop, When};

use crate::model::{Item, now_utc};

pub const PRIORITIES: [(u8, &str); 4] = [(0, "None"), (1, "High"), (5, "Medium"), (9, "Low")];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskForm {
    pub summary: String,
    pub due: Option<Date>,
    pub notes: String,
    pub done: bool,
    pub priority: u8,
    pub calendar: usize,
}

#[derive(Clone, Debug)]
pub struct Task {
    pub cal: usize,
    pub item: usize,
    pub form: TaskForm,
}

fn is_todo(c: &Component) -> bool {
    c.name == "VTODO"
}

fn todo(item: &Item) -> Option<&Component> {
    item.cal.children.iter().find(|c| is_todo(c))
}

fn todo_mut(item: &mut Item) -> Option<&mut Component> {
    item.cal.children.iter_mut().find(|c| is_todo(c))
}

pub fn form_of(c: &Component, calendar: usize) -> TaskForm {
    let status = c.text("STATUS").unwrap_or_default().to_ascii_uppercase();
    let done = status == "COMPLETED" || c.get("COMPLETED").is_some();
    let priority = c
        .text("PRIORITY")
        .and_then(|p| p.trim().parse::<u8>().ok())
        .map_or(0, |p| match p {
            0 => 0,
            1..=4 => 1,
            5 => 5,
            _ => 9,
        });
    TaskForm {
        summary: c.text("SUMMARY").unwrap_or_default(),
        due: c.get("DUE").and_then(When::parse).map(|w| w.civil().date()),
        notes: c.text("DESCRIPTION").unwrap_or_default(),
        done,
        priority,
        calendar,
    }
}

pub fn collect(calendars: &[crate::store::Calendar]) -> Vec<Task> {
    let mut out = Vec::new();
    for (ci, cal) in calendars.iter().enumerate() {
        if !cal.visible {
            continue;
        }
        for (ii, item) in cal.items.iter().enumerate() {
            if let Some(c) = todo(item) {
                out.push(Task {
                    cal: ci,
                    item: ii,
                    form: form_of(c, ci),
                });
            }
        }
    }
    out.sort_by(|a, b| {
        (
            a.form.done,
            a.form.due.is_none(),
            a.form.due,
            a.form.priority_rank(),
        )
            .cmp(&(
                b.form.done,
                b.form.due.is_none(),
                b.form.due,
                b.form.priority_rank(),
            ))
    });
    out
}

impl TaskForm {
    fn priority_rank(&self) -> u8 {
        if self.priority == 0 {
            10
        } else {
            self.priority
        }
    }
}

fn apply(c: &mut Component, form: &TaskForm) {
    c.set(Prop::text("SUMMARY", &form.summary));
    if form.notes.trim().is_empty() {
        c.remove("DESCRIPTION");
    } else {
        c.set(Prop::text("DESCRIPTION", &form.notes));
    }
    match form.due {
        Some(d) => c.set(When::Date(d).prop("DUE")),
        None => c.remove("DUE"),
    }
    if form.priority == 0 {
        c.remove("PRIORITY");
    } else {
        c.set(Prop::new("PRIORITY", form.priority.to_string()));
    }
    set_done(c, form.done);
    let stamp = now_utc();
    c.set(Prop::new("DTSTAMP", stamp.clone()));
    c.set(Prop::new("LAST-MODIFIED", stamp));
}

fn set_done(c: &mut Component, done: bool) {
    if done {
        c.set(Prop::new("STATUS", "COMPLETED"));
        if c.get("COMPLETED").is_none() {
            c.set(Prop::new("COMPLETED", now_utc()));
        }
        c.set(Prop::new("PERCENT-COMPLETE", "100"));
    } else {
        c.set(Prop::new("STATUS", "NEEDS-ACTION"));
        c.remove("COMPLETED");
        c.remove("PERCENT-COMPLETE");
    }
}

pub fn new_task(uid: &str, form: &TaskForm) -> Item {
    let mut cal = Component::calendar();
    let mut t = Component::new("VTODO");
    t.props.push(Prop::new("UID", uid));
    apply(&mut t, form);
    cal.children.push(t);
    Item {
        path: PathBuf::new(),
        cal,
    }
}

pub fn save(item: &mut Item, form: &TaskForm) {
    if let Some(t) = todo_mut(item) {
        apply(t, form);
    }
}

pub fn toggle(item: &mut Item) {
    if let Some(t) = todo_mut(item) {
        let done = form_of(t, 0).done;
        set_done(t, !done);
        let stamp = now_utc();
        t.set(Prop::new("LAST-MODIFIED", stamp));
    }
}
