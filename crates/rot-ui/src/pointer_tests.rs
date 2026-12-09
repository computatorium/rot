//! Pointer routing: presses bubble from the widget under the pointer to
//! the first ancestor that uses them, a claiming area goes first, scrolling
//! reaches areas, and enter/leave describe subtrees.

use super::*;
use crate::tests::ui_with;
use crate::widgets::PointerEvent;

struct Built {
    label: Id<Label>,
    button: Id<Button>,
    other: Id<Label>,
}

fn build(claim: bool) -> (Ui, Built) {
    let mut ids = None;
    let ui = ui_with(400.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column().align(Align::Start));
        let outer = ui.add(
            r,
            PointerArea::new(1).claim_left(claim),
            Layout::column().align(Align::Start),
        );
        let inner = ui.add(outer, PointerArea::new(2), Layout::row());
        let label = ui.add(inner, Label::new("label"), Layout::default());
        let button = ui.add(inner, Button::new("button"), Layout::default());
        let other = ui.add(outer, Label::new("below"), Layout::default());
        ids = Some(Built {
            label,
            button,
            other,
        });
    });
    (ui, ids.unwrap())
}

fn center(ui: &Ui, id: impl Into<WidgetId>) -> (f32, f32) {
    let b = ui.bounds(id).unwrap();
    ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0)
}

fn click(ui: &mut Ui, at: (f32, f32), button: u32) {
    ui.pointer_move(at.0, at.1);
    ui.pointer_button(button, true, 0);
    ui.pointer_button(button, false, 10);
}

fn events(ui: &mut Ui) -> Vec<Event> {
    std::iter::from_fn(|| ui.next_event()).collect()
}

fn pointer(evs: &[Event], tag: u64) -> Vec<PointerEvent> {
    evs.iter()
        .filter_map(|e| match e {
            Event::Pointer(_, t, p) if *t == tag => Some(*p),
            _ => None,
        })
        .collect()
}

fn kinds(v: &[PointerEvent]) -> Vec<&'static str> {
    v.iter()
        .map(|p| match p {
            PointerEvent::Press { .. } => "press",
            PointerEvent::Release { .. } => "release",
            PointerEvent::Click { .. } => "click",
            PointerEvent::Scroll { .. } => "scroll",
            PointerEvent::Enter => "enter",
            PointerEvent::Leave => "leave",
        })
        .collect()
}

fn pressed(v: &[PointerEvent], button: u32) -> bool {
    v.iter()
        .any(|p| matches!(p, PointerEvent::Press { button: b, .. } if *b == button))
}

#[test]
fn a_press_the_content_ignores_goes_to_the_nearest_area_only() {
    let (mut ui, t) = build(false);
    ui.layout();
    let at = center(&ui, t.label);
    for button in [BUTTON_LEFT, BUTTON_RIGHT, BUTTON_MIDDLE] {
        click(&mut ui, at, button);
        let evs = events(&mut ui);
        let inner = pointer(&evs, 2);
        assert!(pressed(&inner, button), "{inner:?}");
        assert!(kinds(&inner).contains(&"click"));
        assert!(
            !pointer(&evs, 1)
                .iter()
                .any(|p| matches!(p, PointerEvent::Press { .. })),
            "the outer area never sees a press the inner one used"
        );
    }
}

#[test]
fn a_button_keeps_left_but_gives_up_other_buttons() {
    let (mut ui, t) = build(false);
    ui.layout();
    let at = center(&ui, t.button);
    click(&mut ui, at, BUTTON_LEFT);
    let evs = events(&mut ui);
    assert!(evs.contains(&Event::Clicked(t.button.id())));
    assert!(!pressed(&pointer(&evs, 2), BUTTON_LEFT));
    click(&mut ui, at, BUTTON_RIGHT);
    let evs = events(&mut ui);
    assert!(!evs.contains(&Event::Clicked(t.button.id())));
    assert!(pressed(&pointer(&evs, 2), BUTTON_RIGHT));
}

#[test]
fn a_claiming_area_takes_left_presses_before_its_content() {
    let (mut ui, t) = build(true);
    ui.layout();
    let at = center(&ui, t.button);
    click(&mut ui, at, BUTTON_LEFT);
    let evs = events(&mut ui);
    assert!(!evs.contains(&Event::Clicked(t.button.id())));
    let outer = pointer(&evs, 1);
    assert!(pressed(&outer, BUTTON_LEFT) && kinds(&outer).contains(&"click"));
    assert!(!pressed(&pointer(&evs, 2), BUTTON_LEFT));
    // Other buttons are not claimed: the button gives them up and the
    // nearest area gets them.
    click(&mut ui, at, BUTTON_RIGHT);
    let evs = events(&mut ui);
    assert!(pressed(&pointer(&evs, 2), BUTTON_RIGHT));
}

#[test]
fn releasing_outside_is_a_release_without_a_click() {
    let (mut ui, t) = build(false);
    ui.layout();
    let at = center(&ui, t.label);
    ui.pointer_move(at.0, at.1);
    ui.pointer_button(BUTTON_MIDDLE, true, 0);
    let away = center(&ui, t.other);
    ui.pointer_move(away.0, away.1);
    ui.pointer_button(BUTTON_MIDDLE, false, 10);
    let evs = events(&mut ui);
    let k = kinds(&pointer(&evs, 2));
    assert!(k.contains(&"release") && !k.contains(&"click"), "{k:?}");
}

#[test]
fn scrolling_reaches_the_nearest_area_and_stops_there() {
    let (mut ui, t) = build(false);
    ui.layout();
    let at = center(&ui, t.label);
    ui.pointer_move(at.0, at.1);
    events(&mut ui);
    ui.scroll(0.0, 15.0, 0, 120);
    let evs = events(&mut ui);
    assert_eq!(
        pointer(&evs, 2),
        [PointerEvent::Scroll {
            dx: 0.0,
            dy: 15.0,
            steps120_x: 0,
            steps120_y: 120
        }]
    );
    assert!(pointer(&evs, 1).is_empty());
}

#[test]
fn enter_and_leave_describe_the_subtree() {
    let (mut ui, t) = build(false);
    ui.layout();
    let a = center(&ui, t.label);
    let b = center(&ui, t.button);
    let c = center(&ui, t.other);
    ui.pointer_move(a.0, a.1);
    events(&mut ui);
    ui.pointer_move(b.0, b.1);
    let evs = events(&mut ui);
    assert!(
        kinds(&pointer(&evs, 2)).is_empty(),
        "moving inside is nothing"
    );
    ui.pointer_move(c.0, c.1);
    let evs = events(&mut ui);
    assert_eq!(kinds(&pointer(&evs, 2)), ["leave"], "left the inner area");
    assert!(pointer(&evs, 1).is_empty(), "still inside the outer one");
    ui.pointer_leave();
    let evs = events(&mut ui);
    assert_eq!(kinds(&pointer(&evs, 1)), ["leave"]);
}

#[test]
fn compact_buttons_are_as_wide_as_their_label_and_labels_elide() {
    let mut ids = None;
    let mut ui = ui_with(400.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::row().align(Align::Start));
        let std = ui.add(r, Button::new("1"), Layout::default());
        let compact = ui.add(
            r,
            Button::new("1").style(ButtonStyle::Compact),
            Layout::default(),
        );
        let label = ui.add(
            r,
            Label::new("a rather long window title").elide(rot_text::Elide::End),
            Layout::default().width(60.0),
        );
        ids = Some((std, compact, label));
    });
    let (std, compact, label) = ids.unwrap();
    ui.layout();
    let h = ui.theme().metrics.control_h;
    assert_eq!(ui.bounds(std).unwrap().w(), h * 2.0);
    assert!(ui.bounds(compact).unwrap().w() < h * 2.0);
    let mut f = crate::tests::Frame::new(&ui);
    f.paint(&mut ui);
    assert_eq!(ui.bounds(label).unwrap().w(), 60.0);
}
