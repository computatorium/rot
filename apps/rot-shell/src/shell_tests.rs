//! Exact-pixel tests of the bar and the notification stack.

use rot_ui::geom::line_px;
use rot_ui::theme::builtin_tokens;
use rot_ui::{Painter, PixelOrder, Rgba, read_pixel};

use crate::config::Config;
use crate::notify::Incoming;
use crate::proto::Protos;
use crate::shell::{Act, Model};
use crate::sys::{Battery, BatteryState};

fn model() -> Model {
    Model::new(Config::default(), &builtin_tokens())
}

fn pixel(buf: &[u8], w: u32, x: u32, y: u32) -> Rgba {
    read_pixel(buf, w, PixelOrder::Bgra, x, y)
}

#[test]
fn the_bar_is_background_with_a_one_pixel_separator_and_tone_blocks() {
    let mut m = model();
    let t = builtin_tokens();
    m.clock_text = "12:00".into();
    m.battery = Some(Battery {
        percent: 5,
        state: BatteryState::Discharging,
        seconds: None,
    });
    for scale in [1.0f32, 2.0] {
        let h = m.bar_height();
        let w = 400u32;
        let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
        let mut buf = vec![0u8; (pw * ph * 4) as usize];
        let mut p = Painter::new(&mut buf, pw, ph, PixelOrder::Bgra);
        let hits = m.paint_bar(&mut p, (w, h), scale, &Protos::default(), None);
        assert_eq!(pixel(&buf, pw, 0, 0), t.colors.background);
        let sep = line_px(1.0, scale) as u32;
        assert_eq!(pixel(&buf, pw, 3, ph - 1), t.colors.separator);
        assert_eq!(pixel(&buf, pw, 3, ph - sep), t.colors.separator);
        assert_eq!(pixel(&buf, pw, 3, ph - sep - 1), t.colors.background);
        // The clock is centred, the battery flush right in the critical colour.
        let clock = hits.iter().find(|h| h.act == Act::Clock).unwrap();
        assert!((clock.b.x0 + clock.b.x1 - 400.0).abs() < 1.0);
        let bat = hits.iter().find(|h| h.act == Act::Battery).unwrap();
        assert_eq!(bat.b.x1, 400.0);
        let x = (bat.b.x0 * scale).round() as u32;
        assert_eq!(pixel(&buf, pw, x, 0), t.colors.urgent);
        assert!(bat.b.y1 <= h as f32);
    }
}

#[test]
fn the_stack_shows_max_visible_cards_with_buttons_winning_over_bodies() {
    let mut m = model();
    for id in 1..=6 {
        m.queue.push(
            Incoming {
                id,
                app: "a".into(),
                summary: format!("n{id}"),
                body: "body <b>text</b>".into(),
                actions: vec!["default".into(), "Open".into(), "r".into(), "Reply".into()],
                urgency: Some(if id == 6 { 2 } else { 1 }),
                transient: false,
                category: String::new(),
                expire_timeout: -1,
            },
            0,
        );
    }
    let (cards, h) = m.layout_notes(1.0);
    // 4 cards plus the "2 more" row, stacked without overlap.
    assert_eq!(cards.len(), 5);
    assert_eq!(cards[0].id, 6, "newest first");
    assert_eq!(cards[4].id, 0);
    for pair in cards.windows(2) {
        assert!(pair[0].b.y1 <= pair[1].b.y0);
    }
    assert!((h - cards[4].b.y1).abs() < 0.01);
    let (pw, ph) = (360u32, h.ceil() as u32);
    let mut buf = vec![0u8; (pw * ph * 4) as usize];
    let mut p = Painter::new(&mut buf, pw, ph, PixelOrder::Bgra);
    let (hits, _) = m.paint_notes(&mut p, 1.0);
    let t = builtin_tokens();
    // The critical card has an urgent border, the others the focus colour.
    assert_eq!(pixel(&buf, pw, 0, 0), t.colors.urgent);
    let y2 = cards[1].b.y0 as u32;
    assert_eq!(pixel(&buf, pw, 0, y2), t.colors.focused);
    let first_body = hits
        .iter()
        .position(|h| matches!(h.act, Act::Body(_)))
        .unwrap();
    assert!(
        hits[..first_body]
            .iter()
            .all(|h| matches!(h.act, Act::Button(..))),
        "buttons come before bodies"
    );
    assert_eq!(hits.len(), 4 * 2);
}

#[test]
fn bodies_are_shaped_once_and_the_cache_follows_the_visible_cards() {
    let mut m = model();
    for id in 1..=2 {
        m.queue.push(
            Incoming {
                id,
                app: "a".into(),
                summary: "s".into(),
                body: "<b>body</b> text".into(),
                actions: vec![],
                urgency: None,
                transient: false,
                category: String::new(),
                expire_timeout: -1,
            },
            0,
        );
    }
    m.layout_notes(1.0);
    assert_eq!(m.body_cache_len(), 2);
    m.layout_notes(1.0);
    assert_eq!(m.body_cache_len(), 2);
    m.queue.close(1, 0);
    m.layout_notes(1.0);
    assert_eq!(m.body_cache_len(), 1);
}
