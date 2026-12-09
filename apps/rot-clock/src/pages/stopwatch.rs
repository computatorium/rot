//! Stopwatch: the time big, three buttons, the laps below.

use std::time::Instant;

use rot_ui::{
    Button, Cell, Column, Id, Label, Layout, SidebarStack, Table, TableModel, TextRole, Tone, Ui,
    WidgetId,
};

use super::{bar, page, role};
use crate::stopwatch::{self as sw, Lap, Stopwatch};

#[derive(Default)]
pub struct LapModel {
    /// Newest first.
    laps: Vec<Lap>,
}

impl TableModel for LapModel {
    fn len(&self) -> usize {
        self.laps.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.laps.get(row).map_or(0, |l| l.n as u64)
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(l) = self.laps.get(row) else {
            return Cell::text("");
        };
        match column {
            0 => Cell::number(l.n),
            1 => Cell::number(sw::text(l.time)),
            2 => Cell::number(sw::text(l.total)),
            _ => match l.vs_best_ms {
                Some(0) => Cell::text("best").tone(Tone::Success),
                Some(ms) => Cell::number(sw::vs_best_text(ms)).tone(Tone::Muted),
                None => Cell::text(""),
            },
        }
    }
}

pub struct WatchPage {
    time: Id<Label>,
    start: Id<Button>,
    lap: Id<Button>,
    reset: Id<Button>,
    table: Id<Table<LapModel>>,
    shown_laps: usize,
}

impl WatchPage {
    pub fn build(ui: &mut Ui, stack: Id<SidebarStack>) -> WatchPage {
        let p = page(ui, stack);
        let time = ui.add(
            p,
            Label::new(sw::text(std::time::Duration::ZERO)),
            Layout::default(),
        );
        role(ui, time, TextRole::Heading);
        let b = bar(ui, p);
        let start = ui.add(b, Button::new("Start"), Layout::default());
        let lap = ui.add(b, Button::new("Lap"), Layout::default());
        let reset = ui.add(b, Button::new("Reset"), Layout::default());
        let table = ui.add(
            p,
            Table::new(
                vec![
                    Column::new("Lap").width(80.0).numeric(true),
                    Column::new("Lap time").width(160.0).numeric(true),
                    Column::new("Total").width(160.0).numeric(true),
                    Column::new("Against best").width(160.0).numeric(true),
                ],
                LapModel::default(),
            )
            .multi(true),
            Layout::default().grow(1.0),
        );
        WatchPage {
            time,
            start,
            lap,
            reset,
            table,
            shown_laps: 0,
        }
    }

    pub fn is_start(&self, w: WidgetId) -> bool {
        w == self.start
    }

    pub fn is_lap(&self, w: WidgetId) -> bool {
        w == self.lap
    }

    pub fn is_reset(&self, w: WidgetId) -> bool {
        w == self.reset
    }

    /// Show the stopwatch as of `now`.
    pub fn refresh(&mut self, ui: &mut Ui, w: &Stopwatch, now: Instant) {
        let t = sw::text(w.elapsed(now));
        ui.update(self.time, |l| l.set_text(t));
        let running = w.running();
        ui.update(self.start, |b| {
            b.set_label(if running {
                "Stop"
            } else if w.is_zero() {
                "Start"
            } else {
                "Resume"
            })
        });
        ui.set_disabled(self.lap, !running);
        ui.set_disabled(self.reset, w.is_zero());
        if w.lap_count() != self.shown_laps {
            self.shown_laps = w.lap_count();
            let mut laps = w.laps();
            laps.reverse();
            if let Some(t) = ui.get_mut(self.table) {
                t.update(|m| m.laps = laps);
                t.select_row(0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_best_lap_is_named_and_the_others_are_compared() {
        let m = LapModel {
            laps: vec![
                Lap {
                    n: 2,
                    time: Duration::from_millis(2500),
                    total: Duration::from_millis(3500),
                    vs_best_ms: Some(1500),
                },
                Lap {
                    n: 1,
                    time: Duration::from_millis(1000),
                    total: Duration::from_millis(1000),
                    vs_best_ms: Some(0),
                },
            ],
        };
        assert_eq!(m.len(), 2);
        assert_eq!(m.key(0), 2);
        let c = |r, col| m.cell(r, col);
        assert_eq!(c(1, 3).text, "best");
        assert_eq!(c(0, 3).text, "+1.50 s");
        assert_eq!(c(0, 2).text, "00:03.50");
    }
}
