//! Timers: presets and a custom time on top, one row per timer below.

use rot_ui::{
    Align, Button, Container, Id, Label, Layout, Progress, SidebarStack, Space, SpinBox, TextInput,
    TextRole, Tone, Ui, WidgetId,
};

use super::{Ctx, bar, page, role};
use crate::moment::hms;
use crate::state::{Phase, State};

/// Minutes of the preset buttons.
pub const PRESETS: [u64; 6] = [1, 3, 5, 10, 15, 30];

/// What a timer row's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Start, pause, resume or restart, by phase.
    Toggle,
    Reset,
    Remove,
}

struct Row {
    id: String,
    container: Id<Container>,
    left: Id<Label>,
    bar: Id<Progress>,
    toggle: Id<Button>,
    reset: Id<Button>,
    remove: Id<Button>,
}

type Shape = Vec<(String, Phase, String)>;

pub struct TimersPage {
    note: Id<Label>,
    presets: Vec<(Id<Button>, u64)>,
    hours: Id<SpinBox>,
    minutes: Id<SpinBox>,
    seconds: Id<SpinBox>,
    label: Id<TextInput>,
    start: Id<Button>,
    holder: Id<Container>,
    rows: Vec<Row>,
    empty: Option<Id<Label>>,
    shape: Option<Shape>,
}

/// The text of a row's start button.
pub fn toggle_label(p: Phase) -> &'static str {
    match p {
        Phase::Idle => "Start",
        Phase::Running => "Pause",
        Phase::Paused => "Resume",
        Phase::Finished => "Restart",
    }
}

impl TimersPage {
    pub fn build(ui: &mut Ui, stack: Id<SidebarStack>) -> TimersPage {
        let p = page(ui, stack);
        let note = ui.add(
            p,
            Label::new("").tone(Tone::Warning).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(note, true);
        let presets_bar = bar(ui, p);
        let presets = PRESETS
            .iter()
            .map(|m| {
                let b = ui.add(
                    presets_bar,
                    Button::new(rot_core::fmt::duration(m * 60)),
                    Layout::default(),
                );
                (b, m * 60)
            })
            .collect();
        let custom = bar(ui, p);
        let spin = |ui: &mut Ui, max: f64, value: f64, suffix: &str| {
            ui.add(
                custom,
                SpinBox::new(0.0, max, value).step(1.0).suffix(suffix),
                Layout::default(),
            )
        };
        let hours = spin(ui, 99.0, 0.0, " h");
        let minutes = spin(ui, 59.0, 5.0, " min");
        let seconds = spin(ui, 59.0, 0.0, " s");
        let label = ui.add(
            custom,
            TextInput::new().placeholder("Label (optional)"),
            Layout::default().grow(1.0),
        );
        let start = ui.add(custom, Button::new("Start timer"), Layout::default());
        let holder = ui.add(
            p,
            Container::new(),
            Layout::scroll().gap(Space::Sm).grow(1.0),
        );
        TimersPage {
            note,
            presets,
            hours,
            minutes,
            seconds,
            label,
            start,
            holder,
            rows: Vec::new(),
            empty: None,
            shape: None,
        }
    }

    /// Which timer button, if any, `w` is.
    pub fn action_of(&self, w: WidgetId) -> Option<(String, Action)> {
        self.rows.iter().find_map(|r| {
            let a = if w == r.toggle {
                Action::Toggle
            } else if w == r.reset {
                Action::Reset
            } else if w == r.remove {
                Action::Remove
            } else {
                return None;
            };
            Some((r.id.clone(), a))
        })
    }

    /// The seconds of the preset button `w`.
    pub fn preset_of(&self, w: WidgetId) -> Option<u64> {
        self.presets.iter().find(|(b, _)| w == *b).map(|(_, s)| *s)
    }

    pub fn is_start(&self, w: WidgetId) -> bool {
        w == self.start
    }

    pub fn is_label(&self, w: WidgetId) -> bool {
        w == self.label
    }

    /// Focus the time fields (Ctrl+N).
    pub fn focus_new(&self, ui: &mut Ui) {
        ui.set_focus(Some(self.minutes.id()));
    }

    /// The time and label typed in the custom row.
    pub fn custom(&self, ui: &Ui) -> (u64, String) {
        let n = |id: Id<SpinBox>| ui.get(id).map_or(0.0, SpinBox::value).max(0.0) as u64;
        let secs = n(self.hours) * 3600 + n(self.minutes) * 60 + n(self.seconds);
        let label = ui
            .get(self.label)
            .map(|l| l.value().to_owned())
            .unwrap_or_default();
        (secs, label)
    }

    pub fn clear_label(&self, ui: &mut Ui) {
        ui.update(self.label, |l| l.set_value(""));
    }

    /// The timer the user is working with: the one whose button has the
    /// focus, else the only one.
    pub fn current(&self, ui: &Ui) -> Option<String> {
        if let Some(f) = ui.focused()
            && let Some((id, _)) = self.action_of(f)
        {
            return Some(id);
        }
        match self.rows.as_slice() {
            [only] => Some(only.id.clone()),
            _ => None,
        }
    }

    pub fn refresh(&mut self, ui: &mut Ui, cx: &Ctx<'_>) {
        ui.set_hidden(self.note, cx.systemd);
        ui.update(self.note, |l| {
            l.set_text(
                "Timers need a systemd user session, and none answers. They count down here but will not ring.",
            )
        });
        let now = cx.unix();
        let shape: Shape = cx
            .state
            .timers
            .iter()
            .map(|t| (t.id.clone(), t.phase(now), t.title()))
            .collect();
        if self.shape.as_ref() != Some(&shape) {
            self.rebuild(ui, &shape);
            self.shape = Some(shape);
        }
        for (row, t) in self.rows.iter().zip(&cx.state.timers) {
            let finished = t.phase(now) == Phase::Finished;
            let text = if finished {
                "Finished".to_owned()
            } else {
                hms(t.remaining(now))
            };
            ui.update(row.left, |l| {
                let a = l.set_text(text);
                let b = l.set_tone(if finished { Tone::Urgent } else { Tone::Normal });
                a || b
            });
            let f = t.fraction(now);
            ui.update(row.bar, |p| p.set_value(f));
        }
    }

    fn rebuild(&mut self, ui: &mut Ui, shape: &Shape) {
        for r in self.rows.drain(..) {
            ui.remove(r.container);
        }
        if let Some(e) = self.empty.take() {
            ui.remove(e);
        }
        if shape.is_empty() {
            self.empty = Some(ui.add(
                self.holder,
                Label::new("No timers. Pick a time above to start one.").tone(Tone::Muted),
                Layout::default(),
            ));
            return;
        }
        let holder = self.holder;
        for (id, phase, title) in shape {
            let container = ui.add(
                holder,
                Container::new(),
                Layout::row().gap(Space::Md).align(Align::Center),
            );
            let m = ui.theme().metrics;
            let name = ui.add(
                container,
                Label::new(title.clone()),
                Layout::default().width(m.form_label_w),
            );
            role(ui, name, TextRole::Strong);
            let m = ui.theme().metrics;
            let left = ui.add(
                container,
                Label::new(""),
                Layout::default().width(m.value_w),
            );
            role(ui, left, TextRole::Title);
            let bar = ui.add(container, Progress::new(), Layout::default().grow(1.0));
            let toggle = ui.add(
                container,
                Button::new(toggle_label(*phase)),
                Layout::default(),
            );
            let reset = ui.add(container, Button::new("Reset"), Layout::default());
            ui.set_disabled(reset, *phase == Phase::Idle);
            let remove = ui.add(container, Button::new("Remove"), Layout::default());
            self.rows.push(Row {
                id: id.clone(),
                container,
                left,
                bar,
                toggle,
                reset,
                remove,
            });
        }
    }
}

/// `2 timers running`.
pub fn summary(state: &State, now: i64) -> String {
    let running = state
        .timers
        .iter()
        .filter(|t| t.phase(now) == Phase::Running)
        .count();
    match running {
        0 => "No timer is running".to_owned(),
        n => format!("{} running", rot_core::fmt::count(n, "timer", "timers")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Timer;

    #[test]
    fn buttons_follow_the_phase() {
        assert_eq!(toggle_label(Phase::Idle), "Start");
        assert_eq!(toggle_label(Phase::Running), "Pause");
        assert_eq!(toggle_label(Phase::Paused), "Resume");
        assert_eq!(toggle_label(Phase::Finished), "Restart");
    }

    #[test]
    fn the_summary_counts_running_timers() {
        let mut s = State::default();
        assert_eq!(summary(&s, 0), "No timer is running");
        let mut a = Timer::new("a".into(), String::new(), 60);
        a.start(0);
        let mut b = Timer::new("b".into(), String::new(), 60);
        b.start(0);
        s.timers = vec![a, b, Timer::new("c".into(), String::new(), 60)];
        assert_eq!(summary(&s, 10), "2 timers running");
        // Both have run out by then.
        assert_eq!(summary(&s, 100), "No timer is running");
    }

    #[test]
    fn presets_are_in_minutes() {
        assert_eq!(PRESETS.iter().sum::<u64>(), 64);
    }
}
