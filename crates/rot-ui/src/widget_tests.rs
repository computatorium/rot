//! Headless tests of the feedback, command and navigation widgets: exact
//! pixels at scales 1 and 1.5, events, change-only damage.

use std::time::Duration;

use super::*;
use crate::geom::line_px;
use crate::tests::{Frame, px_of, ui_with};

fn has(f: &Frame, r: PxRect, c: Rgba) -> bool {
    (r.y0..r.y1).any(|y| (r.x0..r.x1).any(|x| f.px(x, y) == c))
}

fn click(ui: &mut Ui, x: f32, y: f32) {
    ui.pointer_move(x, y);
    ui.pointer_button(BUTTON_LEFT, true, 0);
    ui.pointer_button(BUTTON_LEFT, false, 10);
}

fn drain(ui: &mut Ui) -> Vec<Event> {
    std::iter::from_fn(|| ui.next_event()).collect()
}

#[test]
fn progress_fill_extent_is_exact_and_indeterminate_sweeps() {
    for scale in [1.0, 1.5] {
        let mut p = None;
        let mut ui = ui_with(300.0, 100.0, scale, |ui| {
            let r = ui.root();
            p = Some(ui.add(r, Progress::new(), Layout::default().width(201.0)));
        });
        let p = p.unwrap();
        assert!(ui.update(p, |w| w.set_value(0.37)));
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let c = ui.theme().tokens.colors.clone();
        let r = px_of(&ui, p);
        let lw = line_px(1.0, scale);
        let inner = r.inset(lw);
        let w = fill_px(0.37, inner.w());
        let y = inner.y0 + inner.h() / 2;
        assert_eq!(f.px(r.x0, y), c.separator, "frame, scale {scale}");
        assert_eq!(f.px(inner.x0, y), c.selection);
        assert_eq!(f.px(inner.x0 + w - 1, y), c.selection, "last filled px");
        assert_eq!(f.px(inner.x0 + w, y), c.sunken, "first empty px");
        assert_eq!(f.px(inner.x1 - 1, inner.y1 - 1), c.sunken);
        // Indeterminate: a quarter-width block; at phase 0.5 it is centred.
        ui.update(p, |w| w.set_indeterminate(true) | w.set_phase(0.5));
        f.paint(&mut ui);
        let bw = inner.w() / 4;
        let x0 = inner.x0 - bw + (0.5 * (inner.w() + bw) as f32).round() as i32;
        assert_eq!(f.px(x0 - 1, y), c.sunken);
        assert_eq!(f.px(x0, y), c.selection);
        assert_eq!(f.px(x0 + bw - 1, y), c.selection);
        assert_eq!(f.px(x0 + bw, y), c.sunken);
        // Ticking is frame-independent: two half steps = one whole step.
        let mut a = Progress::new().indeterminate(true);
        let mut b = Progress::new().indeterminate(true);
        a.tick(Duration::from_millis(400));
        a.tick(Duration::from_millis(400));
        b.tick(Duration::from_millis(800));
        assert!((a.phase() - b.phase()).abs() < 1e-6);
        assert!((b.phase() - 0.5).abs() < 1e-6);
        assert!(
            !Progress::new().tick(Duration::from_millis(16)),
            "determinate"
        );
        // Motion off: static stripes one `sm` apart.
        let mut t = theme::builtin_tokens();
        t.motion.enabled = false;
        ui.set_tokens(&t);
        f.paint(&mut ui);
        let sw = crate::geom::px(ui.theme().metrics.sm, scale);
        assert_eq!(f.px(inner.x0, y), c.selection);
        assert_eq!(f.px(inner.x0 + sw - 1, y), c.selection);
        assert_eq!(f.px(inner.x0 + sw, y), c.sunken);
        assert_eq!(f.px(inner.x0 + 2 * sw, y), c.selection);
    }
}

#[test]
fn level_meter_fill_is_exact_and_turns_warning_and_urgent() {
    for scale in [1.0, 1.5] {
        let mut m = None;
        let mut ui = ui_with(300.0, 100.0, scale, |ui| {
            let r = ui.root();
            m = Some(ui.add(
                r,
                LevelMeter::new("CPU").levels(0.6, 0.8),
                Layout::default().width(150.0),
            ));
        });
        let m = m.unwrap();
        let mut f = Frame::new(&ui);
        let c = ui.theme().tokens.colors.clone();
        let mut r = PxRect::default();
        for (v, col) in [(0.3, c.selection), (0.65, c.warning), (0.85, c.urgent)] {
            assert!(ui.update(m, |w| w.set_value(v)));
            f.paint(&mut ui);
            r = px_of(&ui, m);
            let inner = r.inset(line_px(1.0, scale));
            let y = inner.y0 + inner.h() / 2;
            let w = fill_px(v, inner.w());
            assert_eq!(f.px(inner.x0, y), col, "{v} at {scale}");
            assert_eq!(f.px(inner.x0 + w - 1, y), col);
            assert_eq!(f.px(inner.x0 + w, y), c.sunken);
            assert_eq!(f.px(r.x0, y), c.separator);
        }
        // Height: whole pixels of 0.6 × the control height.
        let h = (ui.theme().metrics.control_h * 0.6).round();
        assert_eq!(r.h(), crate::geom::px(h, scale));
    }
    // The Monitor meter's rules: noise ignored, bad numbers are 0.
    let mut m = LevelMeter::new("cpu");
    assert!(m.set_value(0.5));
    assert!(!m.set_value(0.5001));
    assert!(m.set_value(f32::NAN));
    assert_eq!(m.value(), 0.0);
    assert!(m.set_value(7.0));
    assert_eq!(m.value(), 1.0);
    assert_eq!(m.tone(), Tone::Urgent);
    assert_eq!(m.access().value.as_deref(), Some("100%"));
}

#[test]
fn sparkline_and_chart_lines_stay_inside_the_trough() {
    for scale in [1.0, 1.5] {
        let (mut s, mut ch) = (None, None);
        let mut ui = ui_with(400.0, 300.0, scale, |ui| {
            let r = ui.root();
            s = Some(ui.add(
                r,
                Sparkline::new(20).range(0.0, 1.0),
                Layout::default().width(100.0),
            ));
            ch = Some(
                ui.add(
                    r,
                    LineChart::new(10)
                        .range(0.0, 100.0)
                        .series("cpu", Tone::Normal)
                        .series("mem", Tone::Warning),
                    Layout::default().width(200.0).height(81.0),
                ),
            );
        });
        let (s, ch) = (s.unwrap(), ch.unwrap());
        for i in 0..30 {
            let v = ((i * 37) % 11) as f32 / 10.0;
            assert!(ui.update(s, |w| w.push(v)));
        }
        assert!(!ui.update(s, |w| w.push(f32::NAN)), "ignored");
        for _ in 0..10 {
            ui.update(ch, |w| w.push_all(&[100.0, 50.0]));
        }
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let c = ui.theme().tokens.colors.clone();
        let lw = line_px(1.0, scale);
        // Sparkline: everything that is not trough is the line, inside.
        let r = px_of(&ui, s);
        let inner = r.inset(lw);
        let mut line_px_count = 0;
        for y in r.y0..r.y1 {
            for x in r.x0..r.x1 {
                let p = f.px(x, y);
                let inside = x >= inner.x0 && x < inner.x1 && y >= inner.y0 && y < inner.y1;
                if inside {
                    line_px_count += usize::from(p != c.sunken);
                } else {
                    assert_eq!(p, c.separator, "frame at ({x},{y}) scale {scale}");
                }
            }
        }
        assert!(line_px_count > inner.w() as usize, "a line was drawn");
        assert_eq!(ui.get(s).unwrap().values().count(), 20, "ring capacity");
        // Chart: a full series lies on the top row, crisp; the half series
        // on the middle grid line's row; grid lines at quarters.
        let r = px_of(&ui, ch);
        let inner = r.inset(lw);
        let mid_x = (inner.x0 + inner.x1) / 2;
        assert_eq!(f.px(mid_x, inner.y0), c.text, "top series, scale {scale}");
        assert_eq!(f.px(mid_x, inner.y0 + lw), c.sunken);
        let y_half = inner.y0 + ((inner.h() - lw) as f32 * 0.5).round() as i32;
        assert_eq!(f.px(mid_x, y_half), c.warning);
        let g1 = inner.y0 + (inner.h() + 2) / 4;
        assert_eq!(f.px(mid_x, g1), c.separator, "grid line");
        assert_eq!(f.px(mid_x, g1 - 1), c.sunken);
    }
}

#[test]
fn status_bar_message_tone_fields_and_cancel() {
    for scale in [1.0, 1.5] {
        let mut sb = None;
        let mut ui = ui_with(600.0, 100.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column().align(Align::Stretch));
            sb = Some(ui.add(r, StatusBar::new(), Layout::default()));
        });
        let sb = sb.unwrap();
        ui.update(sb, |w| {
            w.set_message("Copy failed", Tone::Urgent)
                | w.set_field("enc", "UTF-8")
                | w.set_progress(Some(ProgressState::new("Copying", Some(0.5))))
        });
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let c = ui.theme().tokens.colors.clone();
        let r = px_of(&ui, sb);
        let lw = line_px(1.0, scale);
        assert_eq!(f.px(r.x0, r.y0), c.separator, "line above");
        assert_eq!(f.px(r.x0, r.y0 + lw), c.background);
        let left = PxRect::new(r.x0, r.y0, r.x0 + r.w() / 4, r.y1);
        assert!(has(&f, left, c.urgent), "message in the urgent tone");
        // A new theme repaints the tone with the new colour.
        let mut t = theme::builtin_tokens();
        t.colors.urgent = Rgba::rgb(1, 200, 3);
        ui.set_tokens(&t);
        f.paint(&mut ui);
        assert!(has(&f, left, Rgba::rgb(1, 200, 3)));
        // Cancel: the status bar's own Clicked.
        let a = ui.access_tree();
        let n = a.iter().find(|n| n.id == sb.id()).unwrap();
        assert_eq!(n.access.role, Role::Status);
        let (_, _, cb) = n.access.items[0].clone();
        drain(&mut ui);
        click(&mut ui, (cb.x0 + cb.x1) / 2.0, (cb.y0 + cb.y1) / 2.0);
        assert_eq!(drain(&mut ui), vec![Event::Clicked(sb.id())]);
        click(&mut ui, r.x0 as f32 / scale + 5.0, (cb.y0 + cb.y1) / 2.0);
        assert!(drain(&mut ui).is_empty(), "only the button cancels");
    }
    let mut s = StatusBar::new();
    s.set_message("Saved", Tone::Success);
    assert!(!s.clear_message_if("Other"));
    assert!(s.clear_message_if("Saved"));
    assert!(s.message().is_none());
    assert!(s.set_field("k", "1") && !s.set_field("k", "1") && s.set_field("k", ""));
    assert_eq!(s.field("k"), None);
}

#[test]
fn search_field_clears_on_escape_and_button_then_lets_escape_through() {
    let mut sf = None;
    let mut ui = ui_with(300.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        sf = Some(ui.add(r, SearchField::new(), Layout::default()));
    });
    let sf = sf.unwrap();
    ui.set_focus(Some(sf.id()));
    for ch in "ab".chars() {
        ui.key(KeyPress::text(&ch.to_string()));
    }
    assert_eq!(ui.get(sf).unwrap().value(), "ab");
    assert_eq!(
        drain(&mut ui),
        vec![Event::Changed(sf.id()), Event::Changed(sf.id())]
    );
    ui.key(KeyPress::new(Key::Enter));
    ui.key(KeyPress::new(Key::Down));
    assert_eq!(
        drain(&mut ui),
        vec![
            Event::Submitted(sf.id()),
            Event::Key(KeyPress::new(Key::Down))
        ]
    );
    ui.key(KeyPress::new(Key::Escape));
    assert_eq!(ui.get(sf).unwrap().value(), "");
    assert_eq!(drain(&mut ui), vec![Event::Changed(sf.id())]);
    ui.key(KeyPress::new(Key::Escape));
    assert_eq!(drain(&mut ui), vec![Event::Cancel], "empty: Esc goes on");
    // The × button: painted only with text; a click clears.
    assert!(ui.update(sf, |w| w.set_value("query")));
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let b = ui.bounds(sf).unwrap();
    let r = px_of(&ui, sf);
    let sunken = ui.theme().tokens.colors.sunken;
    let xr = PxRect::new(r.x1 - r.h(), r.y0, r.x1, r.y1);
    let centre = (xr.x0 + xr.w() / 2, xr.y0 + xr.h() / 2);
    assert_ne!(f.px(centre.0, centre.1), sunken, "the diagonals cross here");
    click(&mut ui, b.x1 - b.h() / 2.0, (b.y0 + b.y1) / 2.0);
    assert_eq!(ui.get(sf).unwrap().value(), "");
    assert_eq!(drain(&mut ui), vec![Event::Changed(sf.id())]);
    f.paint(&mut ui);
    assert_eq!(f.px(centre.0, centre.1), sunken, "no × when empty");
    let a = ui.access_tree();
    assert_eq!(
        a.iter().find(|n| n.id == sf.id()).unwrap().access.role,
        Role::SearchInput
    );
}

fn tools() -> Vec<ToolItem> {
    vec![
        ToolItem::new("nav.back", "Back").tooltip("Go back"),
        ToolItem::new("nav.fwd", "Forward"),
        ToolItem::separator(),
        ToolItem::new("view.hidden", "Hidden").toggle(true),
        ToolItem::new("edit.copy", "Copy"),
        ToolItem::new("edit.paste", "Paste").enabled(false),
    ]
}

#[test]
fn toolbar_clicks_toggles_and_overflow_menu() {
    for scale in [1.0, 1.5] {
        let mut tb = None;
        let mut ui = ui_with(600.0, 100.0, scale, |ui| {
            let r = ui.root();
            tb = Some(ui.add(r, Toolbar::new(tools()), Layout::default()));
        });
        let tb = tb.unwrap();
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        assert_eq!(ui.get(tb).unwrap().overflowed(), 0, "fits");
        let c = ui.theme().tokens.colors.clone();
        let a = ui.access_tree();
        let items = a
            .iter()
            .find(|n| n.id == tb.id())
            .unwrap()
            .access
            .items
            .clone();
        assert_eq!(items.len(), 5);
        // The checked toggle is recessed: dark top-left bevel.
        let (_, checked, hb) = &items[2];
        assert!(*checked);
        let hr = crate::geom::snap(*hb, scale);
        assert_eq!(f.px(hr.x0, hr.y0), c.bevel_dark, "scale {scale}");
        assert_eq!(f.px(hr.x1 - 1, hr.y1 - 1), c.bevel_light);
        // A plain item is flat (window background) until hovered.
        let (_, _, bb) = &items[0];
        let br = crate::geom::snap(*bb, scale);
        assert_eq!(f.px(br.x0, br.y0), c.background);
        ui.pointer_move(bb.x0 + 2.0, bb.y0 + 2.0);
        f.paint(&mut ui);
        assert_eq!(f.px(br.x0, br.y0), c.bevel_light);
        assert_eq!(
            ui.tooltip_target().map(|t| t.1),
            Some("Go back".to_string())
        );
        drain(&mut ui);
        click(&mut ui, bb.x0 + 2.0, bb.y0 + 2.0);
        click(&mut ui, hb.x0 + 2.0, hb.y0 + 2.0);
        let (_, _, pb) = &items[4];
        click(&mut ui, pb.x0 + 2.0, pb.y0 + 2.0);
        assert_eq!(
            drain(&mut ui),
            vec![
                Event::Command("nav.back".into()),
                Event::Command("view.hidden".into())
            ],
            "disabled Paste emits nothing"
        );
        assert_eq!(ui.get(tb).unwrap().is_checked("view.hidden"), Some(false));
        assert!(ui.update(tb, |w| w.set_checked("view.hidden", true)));
        f.paint(&mut ui);
        assert!(!ui.update(tb, |w| w.set_checked("view.hidden", true)));
        assert!(!ui.update(tb, |w| w.set_enabled("edit.copy", true)));
        assert!(!ui.has_damage(), "equal state, no damage");
        // Narrow: the tail goes into the » menu.
        ui.set_layout(tb, Layout::default().width(150.0));
        f.paint(&mut ui);
        let hidden = ui.get(tb).unwrap().overflowed();
        assert!(hidden >= 2, "overflowed {hidden}");
        let r = px_of(&ui, tb);
        let b = ui.bounds(tb).unwrap();
        // Nothing is drawn past the widget.
        assert_eq!(f.px(r.x1, r.y0 + r.h() / 2), c.background);
        ui.take_surface_requests();
        // The » button sits right after the last visible item.
        let a = ui.access_tree();
        let vis = &a.iter().find(|n| n.id == tb.id()).unwrap().access.items;
        let more_x = vis.last().unwrap().2.x1 + 2.0;
        assert!(more_x < b.x1);
        ui.pointer_move(more_x, b.y0 + 2.0);
        ui.pointer_button(BUTTON_LEFT, true, 100);
        ui.pointer_button(BUTTON_LEFT, false, 110);
        let reqs = ui.take_surface_requests();
        assert!(
            matches!(reqs.first(), Some(SurfaceRequest::OpenPopup { owner, .. }) if *owner == tb.id()),
            "overflow menu opens"
        );
        // The last menu entry is the last item (Paste, disabled); choose
        // the first entry instead.
        drain(&mut ui);
        ui.popup_result(tb.id(), PopupResult::Chosen(vec![0]));
        let ev = drain(&mut ui);
        assert_eq!(ev.len(), 1);
        assert!(matches!(&ev[0], Event::Command(c) if c != "nav.back"));
    }
}

#[test]
fn breadcrumbs_elide_leading_segments_into_a_menu() {
    let segs: Vec<String> = ["home", "malcolm", "src", "rot", "crates", "rot-ui"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for scale in [1.0, 1.5] {
        let mut bc = None;
        let mut ui = ui_with(800.0, 100.0, scale, |ui| {
            let r = ui.root();
            bc = Some(ui.add(r, Breadcrumbs::new(segs.clone()), Layout::default()));
        });
        let bc = bc.unwrap();
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        assert_eq!(ui.get(bc).unwrap().elided(), 0);
        let a = ui.access_tree();
        let items = a
            .iter()
            .find(|n| n.id == bc.id())
            .unwrap()
            .access
            .items
            .clone();
        assert_eq!(items.len(), 6);
        drain(&mut ui);
        let (_, _, b3) = &items[3];
        click(&mut ui, b3.x0 + 2.0, b3.y0 + 2.0);
        assert_eq!(drain(&mut ui), vec![Event::SelectionChanged(bc.id(), 3)]);
        // Narrow: leading segments go into "…", the last one stays.
        ui.set_layout(bc, Layout::default().width(120.0));
        f.paint(&mut ui);
        let k = ui.get(bc).unwrap().elided();
        assert!((3..6).contains(&k), "elided {k} at {scale}");
        let a = ui.access_tree();
        let items = a
            .iter()
            .find(|n| n.id == bc.id())
            .unwrap()
            .access
            .items
            .clone();
        assert_eq!(items[0].0, "\u{2026}");
        assert_eq!(items.last().unwrap().0, "rot-ui");
        assert_eq!(items.len(), 1 + 6 - k);
        let r = px_of(&ui, bc);
        let c = ui.theme().tokens.colors.clone();
        assert_eq!(f.px(r.x1, r.y0 + r.h() / 2), c.background, "clipped");
        // Hover on "…" shows the raised bevel; a press opens the menu.
        let mb = items[0].2;
        ui.pointer_move(mb.x0 + 1.0, mb.y0 + 2.0);
        f.paint(&mut ui);
        let mr = crate::geom::snap(mb, scale);
        assert_eq!(f.px(mr.x0, mr.y0), c.bevel_light);
        ui.take_surface_requests();
        ui.pointer_button(BUTTON_LEFT, true, 100);
        ui.pointer_button(BUTTON_LEFT, false, 110);
        assert!(matches!(
            ui.take_surface_requests().first(),
            Some(SurfaceRequest::OpenPopup { .. })
        ));
        drain(&mut ui);
        ui.popup_result(bc.id(), PopupResult::Chosen(vec![1]));
        assert_eq!(drain(&mut ui), vec![Event::SelectionChanged(bc.id(), 1)]);
    }
}

#[test]
fn equal_values_cause_no_damage() {
    let (mut p, mut m, mut s, mut b, mut sp) = (None, None, None, None, None);
    let mut ui = ui_with(400.0, 300.0, 1.5, |ui| {
        let r = ui.root();
        p = Some(ui.add(r, Progress::new(), Layout::default()));
        m = Some(ui.add(r, LevelMeter::new("x"), Layout::default()));
        s = Some(ui.add(r, StatusBar::new(), Layout::default()));
        b = Some(ui.add(
            r,
            Breadcrumbs::new(vec!["a".into(), "b".into()]),
            Layout::default(),
        ));
        sp = Some(ui.add(r, Sparkline::new(4), Layout::default()));
    });
    let (p, m, s, b, sp) = (p.unwrap(), m.unwrap(), s.unwrap(), b.unwrap(), sp.unwrap());
    let mut f = Frame::new(&ui);
    ui.update(p, |w| w.set_value(0.5));
    ui.update(m, |w| w.set_value(0.5));
    ui.update(s, |w| w.set_message("hi", Tone::Normal));
    f.paint(&mut ui);
    assert!(!ui.update(p, |w| w.set_value(0.5)));
    assert!(!ui.update(p, |w| w.tick(Duration::from_millis(16))));
    assert!(!ui.update(m, |w| w.set_value(0.5)));
    assert!(!ui.update(s, |w| w.set_message("hi", Tone::Normal)));
    assert!(!ui.update(s, |w| w.set_progress(None)));
    assert!(!ui.update(s, |w| w.tick(Duration::from_millis(16))));
    assert!(!ui.update(b, |w| w.set_value(vec!["a".into(), "b".into()])));
    assert!(!ui.update(sp, |w| w.set_range(None)));
    assert!(!ui.has_damage());
    assert!(f.paint(&mut ui).is_empty());
    // A change damages that widget only.
    assert!(ui.update(s, |w| w.set_message("hi", Tone::Warning)));
    let d = f.paint(&mut ui);
    let sr = px_of(&ui, s);
    assert!(
        !d.is_empty() && d.iter().all(|r| r.intersects(&sr)),
        "{d:?}"
    );
}
