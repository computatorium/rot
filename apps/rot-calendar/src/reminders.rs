use std::time::Duration;

use anyhow::Result;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use rot_core::ical::Trigger;
use rot_core::locale::{self, DateStyle};
use rot_core::watch::{CONFIG, Watcher};
use rot_desktop::notify::{self, Notification};
use rot_sys::cancel::CancelToken;

use crate::model::{Occ, Status, item_occurrences, plus_days};
use crate::store::{self, Calendar};

const APP: &str = "Calendar";
const LOOKAHEAD: i64 = 48 * 3600;
const GRACE: i64 = 120;
const SNOOZE: Duration = Duration::from_secs(300);
const SHOWN: Duration = Duration::from_secs(1800);
const OPEN: &str = "open";
const LATER: &str = "snooze";
const DISMISS: &str = "dismiss";

pub struct Reminder {
    pub fire: Timestamp,
    pub summary: String,
    pub body: String,
    pub date: String,
}

fn fire_time(t: &Trigger, occ: &Occ, local: &TimeZone) -> Option<Timestamp> {
    match t {
        Trigger::Absolute(ts) => Some(*ts),
        Trigger::Relative { secs, from_end } => {
            let base = if *from_end { occ.end } else { occ.start };
            base.to_zoned(local.clone())
                .ok()?
                .timestamp()
                .checked_add(SignedDuration::from_secs(*secs))
                .ok()
        }
    }
}

fn describe(occ: &Occ) -> String {
    let day = locale::format_date(locale::CivilDate::from(occ.start.date()), DateStyle::Long);
    let mut text = if occ.all_day {
        day
    } else {
        format!(
            "{day}, {}",
            locale::format_time(
                occ.start.hour().unsigned_abs(),
                occ.start.minute().unsigned_abs(),
                None
            )
        )
    };
    if !occ.location.is_empty() {
        text.push_str(&format!("\n{}", occ.location));
    }
    text
}

pub fn between(
    calendars: &[Calendar],
    from: Timestamp,
    to: Timestamp,
    local: &TimeZone,
) -> Vec<Reminder> {
    let today = from.to_zoned(local.clone()).date();
    let first = plus_days(today, -8);
    let last = plus_days(to.to_zoned(local.clone()).date(), 2);
    let mut out = Vec::new();
    for (ci, cal) in calendars.iter().enumerate() {
        for (ii, item) in cal.items.iter().enumerate() {
            let mut occs = Vec::new();
            item_occurrences(item, (ci, ii), first, last, local, &mut occs);
            for occ in occs.iter().filter(|o| o.status != Status::Cancelled) {
                let Some(comp) = item.component_at(occ.rid) else {
                    continue;
                };
                for alarm in comp.children.iter().filter(|c| c.name == "VALARM") {
                    if alarm
                        .text("ACTION")
                        .is_some_and(|a| a.eq_ignore_ascii_case("NONE"))
                    {
                        continue;
                    }
                    let Some(fire) = alarm
                        .get("TRIGGER")
                        .and_then(Trigger::parse)
                        .and_then(|t| fire_time(&t, occ, local))
                    else {
                        continue;
                    };
                    if fire > from && fire <= to {
                        out.push(Reminder {
                            fire,
                            summary: occ.summary.clone(),
                            body: describe(occ),
                            date: occ.start.date().to_string(),
                        });
                    }
                }
            }
        }
    }
    out.sort_by_key(|r| r.fire);
    out
}

fn present(r: Reminder) {
    let spawned = std::thread::Builder::new()
        .name("rot-calendar-reminder".into())
        .spawn(move || {
            let mut shown = 0;
            loop {
                let note = Notification::new(APP, &r.summary)
                    .body(&r.body)
                    .icon("appointment-soon")
                    .action(OPEN, "Open")
                    .action(LATER, "Snooze 5 min")
                    .action(DISMISS, "Dismiss")
                    .resident(true)
                    .timeout_ms(0);
                let answer = match notify::show_and_wait(&note, SHOWN) {
                    Ok((id, answer)) => {
                        let _ = notify::close(id);
                        answer
                    }
                    Err(e) => {
                        eprintln!("rot-calendar: cannot show the reminder: {e:#}");
                        return;
                    }
                };
                match answer.as_deref() {
                    Some(OPEN) => {
                        let argv = vec![
                            "rot-calendar".to_owned(),
                            "--date".to_owned(),
                            r.date.clone(),
                        ];
                        if let Err(e) = rot_desktop::launch::launch(&argv, None) {
                            eprintln!("rot-calendar: {e:#}");
                        }
                        return;
                    }
                    Some(LATER) if shown < 12 => {
                        shown += 1;
                        CancelToken::new().wait_timeout(SNOOZE);
                    }
                    _ => return,
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("rot-calendar: cannot start a reminder thread: {e}");
    }
}

fn arm(watcher: &mut Watcher, calendars: &[Calendar]) {
    if let Ok(root) = store::root() {
        let _ = watcher.add(&root, CONFIG);
    }
    for c in calendars {
        let _ = watcher.add(&c.dir, CONFIG);
    }
}

pub fn run() -> Result<()> {
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let local = rot_core::locale::system_zone();
    let mut watcher = Watcher::new()?;
    if let Ok(root) = store::root() {
        std::fs::create_dir_all(&root)?;
    }
    let mut checked = Timestamp::now()
        .checked_sub(SignedDuration::from_secs(GRACE))
        .unwrap_or(Timestamp::now());
    loop {
        let loaded = store::load(&tokens)?;
        for p in &loaded.problems {
            eprintln!("rot-calendar: {p}");
        }
        arm(&mut watcher, &loaded.calendars);
        let now = Timestamp::now();
        for r in between(&loaded.calendars, checked, now, &local) {
            present(r);
        }
        checked = now;
        let horizon = now
            .checked_add(SignedDuration::from_secs(LOOKAHEAD))
            .unwrap_or(now);
        let wait = between(&loaded.calendars, now, horizon, &local)
            .first()
            .map_or(Duration::from_secs(3600), |r| {
                Duration::from_secs(
                    u64::try_from(r.fire.as_second() - now.as_second()).unwrap_or(0) + 1,
                )
                .min(Duration::from_secs(3600))
            });
        if watcher.wait(Some(wait))? {
            let _ = watcher.drain();
            let quiet = CancelToken::new();
            quiet.wait_timeout(Duration::from_millis(300));
        }
    }
}
