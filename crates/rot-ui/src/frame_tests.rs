//! Headless tests of the frame clock: animation frames, timers, the
//! tooltip delay and idleness (core plan C8, invariant I7).

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::*;
use crate::popup::{PopupSpec, WidgetPopup};
use crate::tests::{Frame, ui_with};

const MS: fn(u64) -> Duration = Duration::from_millis;

/// What a [`Probe`] saw.
#[derive(Default)]
struct Seen {
    fired: Cell<u32>,
    frames: Cell<u32>,
    last: Cell<Option<TimerId>>,
}

/// A widget that counts its timers and frames.
struct Probe {
    seen: Rc<Seen>,
    /// Keep asking for frames this many times.
    more: u32,
}

impl Probe {
    fn new() -> (Probe, Rc<Seen>) {
        let seen = Rc::new(Seen::default());
        let p = Probe {
            seen: Rc::clone(&seen),
            more: 0,
        };
        (p, seen)
    }
}

impl Widget for Probe {
    fn measure(&mut self, _cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        Measured::from((10.0, 10.0))
    }
    fn paint(&mut self, _cx: &mut PaintCx<'_, '_>) {}
    fn frame(&mut self, cx: &mut Cx<'_>, _t: FrameTime) {
        self.seen.frames.set(self.seen.frames.get() + 1);
        if self.more > 0 {
            self.more -= 1;
            cx.request_frame();
        }
    }
    fn timer(&mut self, _cx: &mut Cx<'_>, id: TimerId) {
        assert_eq!(self.seen.last.get(), Some(id));
        self.seen.fired.set(self.seen.fired.get() + 1);
    }
    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        // A press sets a 50 ms timer; a key asks for frames.
        match ev {
            Input::Press { .. } => {
                self.seen.last.set(Some(cx.set_timer(MS(50))));
                true
            }
            Input::Key(_) => {
                self.more = 2;
                cx.request_frame();
                true
            }
            _ => false,
        }
    }
}

fn progress_ui(indeterminate: bool) -> (Ui, Id<Progress>) {
    let mut p = None;
    let ui = ui_with(300.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        p = Some(ui.add(
            r,
            Progress::new().indeterminate(indeterminate),
            Layout::default().width(200.0),
        ));
    });
    (ui, p.unwrap())
}

#[test]
fn indeterminate_progress_asks_for_frames_only_while_visible_and_moving() {
    let (mut ui, p) = progress_ui(true);
    let t0 = Instant::now();
    assert!(ui.wants_frame(), "indeterminate and visible");
    ui.set_visible(false);
    assert!(!ui.wants_frame(), "hidden surfaces run no frames");
    ui.frame(t0);
    assert_eq!(ui.get(p).unwrap().phase(), 0.0, "and nothing moved");
    ui.set_visible(true);
    assert!(ui.wants_frame(), "it resumes where it was");
    // Determinate: no frames.
    assert!(ui.update(p, |w| w.set_indeterminate(false)));
    ui.frame(t0);
    assert!(!ui.wants_frame());
    // Back to indeterminate: frames again; zero motion: none.
    ui.update(p, |w| w.set_indeterminate(true));
    assert!(ui.wants_frame());
    let mut t = theme::builtin_tokens();
    t.motion.enabled = false;
    ui.set_tokens(&t);
    ui.frame(t0);
    assert!(!ui.wants_frame(), "motion off: static stripes, no frames");
    t.motion.enabled = true;
    ui.set_tokens(&t);
    assert!(ui.wants_frame(), "motion on again restarts the sweep");
}

#[test]
fn the_sweep_moves_with_the_frame_clock_and_the_configured_cycle() {
    let (mut ui, p) = progress_ui(true);
    let t0 = Instant::now();
    ui.layout();
    ui.take_damage();
    ui.frame(t0);
    assert_eq!(ui.get(p).unwrap().phase(), 0.0, "first frame: dt = 0");
    assert!(ui.wants_frame(), "it asks again");
    ui.frame(t0 + MS(400));
    ui.frame(t0 + MS(800));
    assert!((ui.get(p).unwrap().phase() - 0.5).abs() < 1e-5, "1600 ms");
    assert!(ui.has_damage(), "every frame repaints the bar");
    // The cycle is a setting.
    let mut t = theme::builtin_tokens();
    t.motion.sweep_ms = 800;
    ui.set_tokens(&t);
    let at = t0 + MS(800);
    ui.frame(at);
    ui.frame(at + MS(400));
    assert!((ui.get(p).unwrap().phase() - 0.0).abs() < 1e-5, "0.5 + 0.5");
}

#[test]
fn a_run_of_frames_ends_when_widgets_stop_asking() {
    let (probe, seen) = Probe::new();
    let mut id = None;
    let mut ui = ui_with(100.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        id = Some(ui.add(r, probe, Layout::default()));
    });
    let id = id.unwrap();
    ui.layout();
    assert!(!ui.wants_frame());
    ui.set_focus(Some(id.id()));
    ui.key(KeyPress::new(Key::Char('a')));
    let t0 = Instant::now();
    let mut n = 0;
    while ui.wants_frame() {
        ui.frame(t0 + MS(16 * n));
        n += 1;
        assert!(n < 10);
    }
    assert_eq!((seen.frames.get(), n), (3, 3), "asked for 1 + 2 more");
    assert!(!ui.wants_frame());
}

#[test]
fn a_timer_fires_once_at_its_deadline_and_then_nothing_is_queued() {
    let (probe, seen) = Probe::new();
    let mut id = None;
    let mut ui = ui_with(100.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        id = Some(ui.add(r, probe, Layout::default()));
    });
    let id = id.unwrap();
    ui.layout();
    assert_eq!(ui.next_deadline(), None);
    let b = ui.bounds(id).unwrap();
    let before = Instant::now();
    ui.pointer_move(b.x0 + 1.0, b.y0 + 1.0);
    ui.pointer_button(BUTTON_LEFT, true, 0);
    let after = Instant::now();
    let at = ui.next_deadline().unwrap();
    assert!(at >= before + MS(50) && at <= after + MS(50), "now + 50 ms");
    ui.fire_timers(at - Duration::from_nanos(1));
    assert_eq!(seen.fired.get(), 0, "not before the deadline");
    ui.fire_timers(at);
    assert_eq!(seen.fired.get(), 1);
    assert_eq!(ui.next_deadline(), None);
    ui.fire_timers(at + MS(500));
    assert_eq!(seen.fired.get(), 1, "exactly once");
}

#[test]
fn cancelled_and_orphaned_timers_never_fire() {
    let (probe, seen) = Probe::new();
    let mut id = None;
    let mut ui = ui_with(100.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        id = Some(ui.add(r, probe, Layout::default()));
    });
    let id = id.unwrap();
    ui.layout();
    let b = ui.bounds(id).unwrap();
    ui.pointer_move(b.x0 + 1.0, b.y0 + 1.0);
    ui.pointer_button(BUTTON_LEFT, true, 0);
    ui.pointer_button(BUTTON_LEFT, false, 5);
    assert!(seen.last.get().is_some() && ui.next_deadline().is_some());
    // Removing the widget cancels its timers.
    ui.remove(id);
    assert_eq!(ui.next_deadline(), None);
    ui.fire_timers(Instant::now() + MS(500));
    assert_eq!(seen.fired.get(), 0);
}

#[test]
fn the_tooltip_delay_is_a_timer_that_opens_the_popup_when_it_fires() {
    let mut b = None;
    let mut ui = ui_with(200.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        b = Some(ui.add(r, Button::new("Go"), Layout::default()));
    });
    let b = b.unwrap();
    ui.set_tooltip(b, Some("Start the thing".into()));
    ui.layout();
    ui.sync_tooltip(true);
    assert_eq!(ui.next_deadline(), None, "nothing hovered, nothing armed");
    let r = ui.bounds(b).unwrap();
    ui.pointer_move(r.x0 + 2.0, r.y0 + 2.0);
    let before = Instant::now();
    ui.sync_tooltip(true);
    let delay = MS(u64::from(theme::tooltip_delay_ms(&ui.theme().tokens)));
    let at = ui.next_deadline().unwrap();
    assert!(at >= before + delay && at <= Instant::now() + delay);
    // Syncing again for the same target keeps the one timer.
    ui.sync_tooltip(true);
    assert_eq!(ui.next_deadline(), Some(at));
    assert!(ui.take_surface_requests().is_empty());
    ui.fire_timers(at);
    let reqs = ui.take_surface_requests();
    assert!(
        matches!(&reqs[..], [SurfaceRequest::OpenPopup { owner, .. }] if *owner == b.id()),
        "the popup is requested at the deadline"
    );
    assert_eq!(ui.next_deadline(), None);
    // Leaving closes it.
    ui.pointer_move(190.0, 90.0);
    ui.sync_tooltip(true);
    assert!(matches!(
        &ui.take_surface_requests()[..],
        [SurfaceRequest::CloseTooltip]
    ));
}

#[test]
fn a_tooltip_dismissed_or_left_before_its_delay_never_opens() {
    let mut b = None;
    let mut ui = ui_with(200.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        b = Some(ui.add(r, Button::new("Go"), Layout::default()));
    });
    let b = b.unwrap();
    ui.set_tooltip(b, Some("Tip".into()));
    ui.layout();
    let r = ui.bounds(b).unwrap();
    ui.pointer_move(r.x0 + 2.0, r.y0 + 2.0);
    ui.sync_tooltip(true);
    assert!(ui.next_deadline().is_some());
    ui.dismiss_tooltip();
    assert_eq!(ui.next_deadline(), None);
    ui.sync_tooltip(false);
    assert_eq!(ui.next_deadline(), None, "inactive surfaces arm nothing");
    ui.sync_tooltip(true);
    ui.pointer_move(190.0, 90.0);
    ui.sync_tooltip(true);
    assert_eq!(ui.next_deadline(), None);
    ui.fire_timers(Instant::now() + MS(2000));
    assert!(ui.take_surface_requests().is_empty());
}

#[test]
fn a_settled_ui_wants_no_frame_and_has_no_deadline() {
    let mut ui = ui_with(300.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        ui.add(r, Label::new("Name"), Layout::default());
        ui.add(r, Button::new("OK"), Layout::default());
        ui.add(r, Progress::new().label("3 of 10"), Layout::default());
        ui.add(r, StatusBar::new(), Layout::default());
    });
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    assert!(!ui.wants_frame());
    assert_eq!(ui.next_deadline(), None);
    // Hover, focus and repaints arm nothing.
    ui.pointer_move(20.0, 20.0);
    ui.focus_next(true);
    ui.sync_tooltip(true);
    f.paint(&mut ui);
    assert!(!ui.wants_frame() && ui.next_deadline().is_none());
}

#[test]
fn the_status_bar_sweeps_while_it_shows_indeterminate_progress() {
    let mut s = None;
    let mut ui = ui_with(300.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        s = Some(ui.add(r, StatusBar::new(), Layout::default()));
    });
    let s = s.unwrap();
    assert!(!ui.wants_frame());
    ui.update(s, |w| {
        w.set_progress(Some(ProgressState::new("Copying", None)))
    });
    assert!(ui.wants_frame());
    ui.update(s, |w| {
        w.set_progress(Some(ProgressState::new("Copying", Some(0.5))))
    });
    ui.frame(Instant::now());
    assert!(!ui.wants_frame(), "determinate stops the sweep");
}

#[test]
fn the_app_can_open_a_popup_for_a_widget() {
    let mut b = None;
    let mut ui = ui_with(200.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        b = Some(ui.add(r, Button::new("Go"), Layout::default()));
    });
    let b = b.unwrap();
    let panel = || WidgetPopup::boxed(crate::widgets::TooltipPanel::new("x"));
    ui.open_popup(b, PopupSpec::at_point(4.0, 4.0, panel()));
    let reqs = ui.take_surface_requests();
    assert!(matches!(&reqs[..], [SurfaceRequest::OpenPopup { owner, .. }] if *owner == b.id()));
    // A removed owner opens nothing; a live one is closed with its widget.
    let gone = b.id();
    ui.remove(b);
    ui.open_popup(gone, PopupSpec::at_point(4.0, 4.0, panel()));
    assert!(
        ui.take_surface_requests()
            .iter()
            .all(|r| !matches!(r, SurfaceRequest::OpenPopup { .. }))
    );
}
