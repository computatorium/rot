//! The bar and the notification stack as widget trees: what a change
//! costs, and exact pixels of the frames.

use jiff::Timestamp;
use rot_base::stats::{self, Stat};
use rot_ui::theme::builtin_tokens;
use rot_ui::{Painter, PixelOrder, PxRect, Rgba, Ui, WidgetId, read_pixel};

use crate::bar::{self, Bar, BarData, Face, tray_spec};
use crate::config::Config;
use crate::notes::{self, Notes};
use crate::notify::Incoming;
use crate::proto::Protos;
use crate::shell::Model;
use crate::sys::{Battery, BatteryState};
use crate::target::Target;
use crate::tray::{Item, Pixmap};

const BAR_W: f32 = 800.0;

fn bar_ui(model: &Model, scale: f32) -> (Ui, Bar) {
    let mut ui = Ui::new(&builtin_tokens());
    let mut bar = Bar::build(&mut ui, &model.cfg.bar);
    let protos = Protos::default();
    bar.sync(
        &mut ui,
        &BarData {
            model,
            protos: &protos,
            output: None,
        },
    );
    let h = bar::height(&ui.theme().metrics);
    ui.resize(BAR_W, h as f32, scale);
    ui.layout();
    (ui, bar)
}

fn paint(ui: &mut Ui, buf: &mut [u8]) -> Vec<PxRect> {
    let (w, h) = ui.buffer_size();
    let damage = ui.take_damage();
    let mut p = Painter::new(buf, w, h, PixelOrder::Rgba);
    ui.paint(&mut p, damage.rects());
    damage.rects().to_vec()
}

fn pixel(buf: &[u8], w: u32, x: i32, y: i32) -> Rgba {
    read_pixel(buf, w, PixelOrder::Rgba, x as u32, y as u32)
}

fn model() -> Model {
    let mut m = Model::new(Config::default());
    m.clock_text = "Wed 09 Dec  12:00".into();
    m.battery = Some(Battery {
        percent: 50,
        state: BatteryState::Discharging,
        seconds: None,
    });
    m
}

/// Leaf measures a clock text change costs in a bar with this
/// configuration, and the damage it causes.
fn clock_change(cfg: Config, scale: f32) -> (u64, u64, Vec<PxRect>, PxRect) {
    let mut m = Model::new(cfg);
    m.clock_text = "Wed 09 Dec  12:00".into();
    m.battery = model().battery;
    let (mut ui, mut bar) = bar_ui(&m, scale);
    let (w, h) = ui.buffer_size();
    let mut buf = vec![0u8; (w * h * 4) as usize];
    paint(&mut ui, &mut buf);
    let area = bar.area(Target::Clock).expect("clock area");
    let clock = rot_ui::geom::snap(ui.bounds(area).expect("laid out"), scale);

    m.clock_text = "Wed 09 Dec  12:01".into();
    stats::reset();
    bar.sync(
        &mut ui,
        &BarData {
            model: &m,
            protos: &Protos::default(),
            output: None,
        },
    );
    ui.layout();
    let (measures, shapes) = (stats::get(Stat::Measure), stats::get(Stat::Shape));
    let damage = paint(&mut ui, &mut buf);
    // The same text again costs nothing.
    stats::reset();
    bar.sync(
        &mut ui,
        &BarData {
            model: &m,
            protos: &Protos::default(),
            output: None,
        },
    );
    ui.layout();
    assert_eq!(stats::get(Stat::Measure), 0);
    assert!(!ui.has_damage());
    (measures, shapes, damage, clock)
}

#[test]
fn a_clock_change_measures_and_shapes_one_label_and_damages_only_it() {
    for scale in [1.0f32, 2.0] {
        let mut alone = Config::default();
        alone.bar.left.clear();
        alone.bar.right.clear();
        let (alone_measures, ..) = clock_change(alone, scale);
        let (measures, shapes, damage, clock) = clock_change(Config::default(), scale);
        // Every other cell answers from the layout cache: the cost is the
        // clock label's own, as in a bar with nothing else.
        assert_eq!(measures, alone_measures, "scale {scale}");
        assert!(shapes <= 1, "scale {scale}: {shapes} shapes");
        assert_eq!(damage.len(), 1, "{damage:?}");
        assert!(
            damage.iter().all(|d| d.intersect(&clock) == *d),
            "{damage:?} outside the clock {clock:?}"
        );
    }
}

#[test]
fn the_bar_is_background_over_a_one_pixel_separator_and_the_battery_fill_follows_its_level() {
    let t = builtin_tokens();
    let mut m = model();
    m.battery = Some(Battery {
        percent: 5,
        state: BatteryState::Discharging,
        seconds: None,
    });
    for scale in [1.0f32, 2.0] {
        let (mut ui, bar) = bar_ui(&m, scale);
        let (w, h) = ui.buffer_size();
        let mut buf = vec![0u8; (w * h * 4) as usize];
        paint(&mut ui, &mut buf);
        let line = rot_ui::geom::line_px(1.0, scale);
        let (w, h) = (w as i32, h as i32);
        assert_eq!(pixel(&buf, w as u32, 3, 0), t.colors.background);
        assert_eq!(pixel(&buf, w as u32, 3, h - 1), t.colors.separator);
        assert_eq!(pixel(&buf, w as u32, 3, h - line), t.colors.separator);
        assert_eq!(pixel(&buf, w as u32, 3, h - line - 1), t.colors.background);
        // The centred clock; the critical battery flush right, filled urgent.
        let clock = bar.area(Target::Clock).and_then(|a| ui.bounds(a));
        let clock = clock.expect("clock");
        assert!((clock.x0 + clock.x1 - BAR_W).abs() < 1.0, "{clock:?}");
        let x = w - 1 - (ui.theme().metrics.sm * scale) as i32;
        assert_eq!(pixel(&buf, w as u32, x, 0), t.colors.urgent);
    }
}

fn pixmap_item() -> Item {
    Item {
        id: ":1.7/StatusNotifierItem".into(),
        title: "Mail".into(),
        pixmaps: vec![Pixmap {
            w: 2,
            h: 2,
            argb: vec![255; 16],
        }],
        ..Item::default()
    }
}

#[test]
fn a_tray_pixmap_becomes_an_image_and_names_stay_names() {
    let mut m = model();
    m.tray = vec![pixmap_item()];
    let (mut ui, bar) = bar_ui(&m, 1.0);
    let (w, h) = ui.buffer_size();
    let mut buf = vec![0u8; (w * h * 4) as usize];
    paint(&mut ui, &mut buf);
    let cell = bar.area(Target::Tray(0)).and_then(|a| ui.bounds(a));
    let cell = cell.expect("tray cell");
    // The pixmap is opaque white on the bar's background: painted at once,
    // from memory.
    let c = rot_ui::geom::snap(cell, 1.0);
    let mid = pixel(&buf, w, (c.x0 + c.x1) / 2, (c.y0 + c.y1) / 2);
    assert_eq!(
        mid,
        Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 255
        }
    );

    let named = Item {
        icon_name: "mail-unread".into(),
        ..pixmap_item()
    };
    let spec = tray_spec(0, &named, &builtin_tokens().colors, 24);
    assert!(
        matches!(spec.face, Face::Named(_)),
        "a themed icon name wins over the pixmap"
    );
}

fn incoming(id: u32, urgency: Option<u8>) -> Incoming {
    Incoming {
        id,
        app: "app".into(),
        summary: format!("n{id}"),
        body: "body <b>text</b>".into(),
        actions: vec!["default".into(), "Open".into(), "r".into(), "Reply".into()],
        urgency,
        transient: false,
        category: String::new(),
        expire_timeout: -1,
        at: Timestamp::UNIX_EPOCH,
    }
}

fn notes_ui(m: &Model, scale: f32) -> (Ui, Notes) {
    let mut ui = Ui::new(&builtin_tokens());
    notes::style_root(&mut ui);
    let mut notes = Notes::default();
    notes.sync(&mut ui, &m.queue, &m.cfg.notifications);
    let width = m.cfg.notifications.width as f32;
    let (_, h) = ui.preferred_size(Some(width));
    ui.resize(width, h.ceil(), scale);
    ui.layout();
    (ui, notes)
}

fn card_of(ui: &Ui, notes: &Notes, id: u32) -> WidgetId {
    notes
        .card(id)
        .filter(|c| ui.bounds(*c).is_some())
        .expect("card")
}

#[test]
fn cards_are_framed_in_separator_or_urgent_never_the_accent() {
    let t = builtin_tokens();
    let mut m = Model::new(Config::default());
    for id in 1..=6 {
        m.queue
            .push(incoming(id, Some(if id == 6 { 2 } else { 1 })), 0);
    }
    for scale in [1.0f32, 2.0] {
        let (mut ui, notes) = notes_ui(&m, scale);
        let (w, h) = ui.buffer_size();
        let mut buf = vec![0u8; (w * h * 4) as usize];
        paint(&mut ui, &mut buf);
        let top = |id| {
            let b = ui.bounds(card_of(&ui, &notes, id)).expect("bounds");
            rot_ui::geom::snap(b, scale)
        };
        // Newest first: the critical card on top with an urgent frame.
        let first = top(6);
        assert_eq!(first.y0, 0);
        assert_eq!(pixel(&buf, w, first.x0, first.y0), t.colors.urgent);
        let second = top(5);
        assert!(second.y0 >= first.y1, "cards do not overlap");
        assert_eq!(pixel(&buf, w, second.x0, second.y0), t.colors.separator);
        assert_ne!(pixel(&buf, w, second.x0, second.y0), t.colors.focused);
        // Inside the frame the card is the surface colour.
        let inside = rot_ui::geom::line_px(1.0, scale) + 1;
        assert_eq!(
            pixel(&buf, w, second.x0 + inside, second.y0 + inside),
            t.colors.surface
        );
        // Four visible cards and the "2 more" row.
        assert_eq!(notes.len(), 5);
    }
}

#[test]
fn only_cards_from_the_first_difference_are_rebuilt() {
    let mut m = Model::new(Config::default());
    for id in 1..=3 {
        m.queue.push(incoming(id, None), 0);
    }
    let (mut ui, mut notes) = notes_ui(&m, 1.0);
    let ids = |ui: &Ui, notes: &Notes| -> Vec<WidgetId> {
        [3, 2, 1].iter().map(|i| card_of(ui, notes, *i)).collect()
    };
    let before = ids(&ui, &notes);
    // Nothing changed: nothing is rebuilt.
    stats::reset();
    notes.sync(&mut ui, &m.queue, &m.cfg.notifications);
    ui.layout();
    assert_eq!(stats::get(Stat::Measure), 0);
    assert_eq!(ids(&ui, &notes), before);
    // Replacing the middle one rebuilds it and those after it only.
    m.queue.push(incoming(2, None), 0);
    notes.sync(&mut ui, &m.queue, &m.cfg.notifications);
    let after = ids(&ui, &notes);
    assert_eq!(after.first(), before.first());
    assert_ne!(after.get(1), before.get(1));
}
