#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // tests

use rot_layout::{
    Dir, Layout, LayoutMode, OutputId, Pattern, Placement, Point, Position, PxRect, Rect, Rule,
    RuleActions, RuleMatch, State, Tags, WindowId, WindowKind, WindowProps, default_rules, place,
    snap, snap_floating,
};

const O1: OutputId = OutputId(1);
const O2: OutputId = OutputId(2);
const FULL: Rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);

fn w(i: u64) -> WindowId {
    WindowId(i)
}

fn state() -> State {
    let mut s = State::default();
    s.add_output(O1, "DP-1", FULL, FULL, 1.0);
    s
}

fn add(s: &mut State, ids: &[u64]) {
    for &i in ids {
        s.add_window(w(i), WindowProps::default(), &default_rules());
    }
}

fn place_of(s: &State, id: u64) -> Placement {
    s.arrange().into_iter().find(|p| p.id == w(id)).unwrap()
}

fn visible(s: &State) -> Vec<u64> {
    s.arrange()
        .iter()
        .filter(|p| p.visible)
        .map(|p| p.id.0)
        .collect()
}

#[test]
fn window_on_two_tags_shows_on_either() {
    let mut s = state();
    add(&mut s, &[1, 2]);
    s.tag_window(w(1), Tags::single(0) | Tags::single(2));
    s.tag_window(w(2), Tags::single(1));
    assert_eq!(visible(&s), vec![1]);
    s.view(O1, Tags::single(2));
    assert_eq!(visible(&s), vec![1]);
    s.view(O1, Tags::single(1));
    assert_eq!(visible(&s), vec![2]);
    assert!(
        !s.tag_window(w(2), Tags::NONE),
        "a window always keeps a tag"
    );
}

#[test]
fn viewing_several_tags_merges_them() {
    let mut s = state();
    add(&mut s, &[1]);
    s.view(O1, Tags::single(1));
    add(&mut s, &[2]); // opens on the primary tag
    assert_eq!(s.window(w(2)).unwrap().tags, Tags::single(1));
    s.toggle_view(O1, Tags::single(0));
    assert_eq!(visible(&s), vec![1, 2]);
    assert_eq!(s.output(O1).unwrap().primary(), 0);
    // Tiled side by side across both tags.
    assert_eq!(
        place_of(&s, 1).rect_px.right() + 3,
        place_of(&s, 2).rect_px.x
    );
    s.view_previous(O1);
    assert_eq!(s.output(O1).unwrap().visible(), Tags::single(1));
}

#[test]
fn synchronized_group_switches_together() {
    let mut s = state();
    let r2 = Rect::new(1920.0, 0.0, 1280.0, 1024.0);
    s.add_output(O2, "HDMI-A-1", r2, r2, 1.0);
    s.add_output(
        OutputId(3),
        "DP-2",
        r2.offset(1280.0, 0.0),
        r2.offset(1280.0, 0.0),
        1.0,
    );
    s.set_group(O1, Some(7));
    s.set_group(O2, Some(7));
    s.view(O2, Tags::single(4));
    assert_eq!(s.output(O1).unwrap().visible(), Tags::single(4));
    assert_eq!(s.output(O2).unwrap().visible(), Tags::single(4));
    assert_eq!(s.output(OutputId(3)).unwrap().visible(), Tags::single(0));
    assert_eq!(s.focused_output(), Some(O2));
}

#[test]
fn focus_falls_back_through_history_on_close() {
    let mut s = state();
    add(&mut s, &[1, 2, 3]);
    assert_eq!(s.focused(), Some(w(3)));
    s.focus(w(1));
    s.focus(w(2));
    s.remove_window(w(2));
    assert_eq!(s.focused(), Some(w(1)));
    s.remove_window(w(1));
    assert_eq!(s.focused(), Some(w(3)));
    assert_eq!(s.focus_history(O1), vec![w(3)]);
}

#[test]
fn focus_moves_to_new_tag_and_back() {
    let mut s = state();
    add(&mut s, &[1]);
    s.view(O1, Tags::single(1));
    assert_eq!(s.focused(), None);
    add(&mut s, &[2]);
    s.view(O1, Tags::single(0));
    assert_eq!(s.focused(), Some(w(1)));
    // Focusing a hidden window views its tag.
    s.focus(w(2));
    assert_eq!(s.output(O1).unwrap().visible(), Tags::single(1));
}

#[test]
fn focus_dir_picks_geometric_neighbour() {
    let mut s = state();
    add(&mut s, &[1, 2, 3]); // master 1 left; 2 over 3 right
    s.focus(w(3));
    assert!(s.focus_dir(Dir::Up));
    assert_eq!(s.focused(), Some(w(2)));
    assert!(!s.focus_dir(Dir::Up));
    assert!(s.focus_dir(Dir::Left));
    assert_eq!(s.focused(), Some(w(1)));
    // Both stack windows touch the master: the most recent one wins.
    assert!(s.focus_dir(Dir::Right));
    assert_eq!(s.focused(), Some(w(2)));
}

#[test]
fn focus_dir_crosses_outputs() {
    let mut s = state();
    let r2 = Rect::new(1920.0, 0.0, 1280.0, 1024.0);
    s.add_output(O2, "HDMI-A-1", r2, r2, 2.0);
    add(&mut s, &[1]);
    s.focus_output(O2);
    add(&mut s, &[2]);
    assert_eq!(s.window(w(2)).unwrap().output, Some(O2));
    s.focus(w(1));
    assert!(s.focus_dir(Dir::Right));
    assert_eq!((s.focused(), s.focused_output()), (Some(w(2)), Some(O2)));
    // Output-local physical pixels at scale 2.
    assert_eq!(place_of(&s, 2).rect_px, PxRect::new(0, 0, 2560, 2048));
}

#[test]
fn focus_next_cycles_in_tiling_order() {
    let mut s = state();
    add(&mut s, &[1, 2, 3]);
    s.focus_next(true);
    assert_eq!(s.focused(), Some(w(1)));
    s.focus_next(false);
    assert_eq!(s.focused(), Some(w(3)));
}

#[test]
fn rules_float_dialogs_centered() {
    let mut s = state();
    add(&mut s, &[1]);
    let props = WindowProps {
        kind: WindowKind::Dialog,
        size: Some((400.0, 300.0)),
        ..Default::default()
    };
    s.add_window(w(2), props, &default_rules());
    let p = place_of(&s, 2);
    assert!(p.floating && p.visible);
    assert_eq!(p.rect, Rect::new(760.0, 390.0, 400.0, 300.0));
    assert!(p.z > place_of(&s, 1).z);
    // The tiled window keeps the whole area.
    assert_eq!(place_of(&s, 1).rect_px, snap(FULL, 1.0));
}

#[test]
fn popups_float_without_taking_focus() {
    let mut s = state();
    add(&mut s, &[1]);
    let props = WindowProps {
        kind: WindowKind::Popup,
        size: Some((100.0, 50.0)),
        ..Default::default()
    };
    s.add_window(w(2), props, &default_rules());
    assert!(place_of(&s, 2).floating && place_of(&s, 2).visible);
    assert_eq!(s.focused(), Some(w(1)));
    assert!(s.move_floating(w(2), Rect::new(10.0, 20.0, 100.0, 50.0)));
    assert_eq!(place_of(&s, 2).rect, Rect::new(10.0, 20.0, 100.0, 50.0));
}

#[test]
fn transients_center_on_parent() {
    let mut s = state();
    add(&mut s, &[1, 2]); // 2 is the right stack column
    let props = WindowProps {
        parent: Some(w(2)),
        size: Some((200.0, 100.0)),
        ..Default::default()
    };
    s.add_window(w(3), props, &default_rules());
    let parent = place_of(&s, 2).rect.center();
    let child = place_of(&s, 3).rect.center();
    assert_eq!(child, parent);
}

#[test]
fn rules_apply_all_matches_later_wins() {
    let mut rules = default_rules();
    rules.push(Rule {
        matches: RuleMatch {
            app_id: Some(Pattern::parse("org.gnome.*")),
            ..Default::default()
        },
        actions: RuleActions {
            floating: Some(true),
            tags: Some(Tags::single(3)),
            ..Default::default()
        },
    });
    rules.push(Rule {
        matches: RuleMatch {
            title: Some(Pattern::parse("*Preferences*")),
            ..Default::default()
        },
        actions: RuleActions {
            floating: Some(false),
            ..Default::default()
        },
    });
    let mut s = state();
    let props = |title: &str| WindowProps {
        app_id: "org.gnome.Nautilus".into(),
        title: title.into(),
        ..Default::default()
    };
    s.add_window(w(1), props("Home"), &rules);
    s.add_window(w(2), props("Nautilus Preferences"), &rules);
    let (a, b) = (s.window(w(1)).unwrap(), s.window(w(2)).unwrap());
    assert!(a.floating && !b.floating);
    assert_eq!((a.tags, b.tags), (Tags::single(3), Tags::single(3)));
}

#[test]
fn patterns() {
    let m = |p: &str, s: &str| Pattern::parse(p).matches(s);
    assert!(m("firefox", "firefox") && !m("firefox", "firefox-esr"));
    assert!(m("fire*", "firefox") && m("*fox", "firefox") && m("*ref*", "firefox"));
    assert!(m("*", "") && !m("*x*", "abc"));
    assert_eq!(String::from(Pattern::parse("*ab*")), "*ab*");
}

#[test]
fn scratchpad_toggles_and_returns_focus() {
    let mut s = state();
    add(&mut s, &[1]);
    let rules = vec![Rule {
        matches: RuleMatch {
            app_id: Some(Pattern::parse("term-scratch")),
            ..Default::default()
        },
        actions: RuleActions {
            scratchpad: Some("term".into()),
            ..Default::default()
        },
    }];
    let props = WindowProps {
        app_id: "term-scratch".into(),
        ..Default::default()
    };
    s.add_window(w(2), props, &rules);
    assert!(!s.is_visible(w(2)));
    assert_eq!(s.focused(), Some(w(1)));
    assert!(s.scratchpad_toggle("term"));
    assert!(s.is_visible(w(2)) && place_of(&s, 2).floating);
    assert_eq!(s.focused(), Some(w(2)));
    // Scratchpads ignore tags.
    s.view(O1, Tags::single(5));
    assert!(s.is_visible(w(2)));
    s.view(O1, Tags::single(0));
    s.scratchpad_toggle("term");
    assert!(!s.is_visible(w(2)));
    assert_eq!(s.focused(), Some(w(1)));
    assert!(!s.scratchpad_toggle("missing"));
}

#[test]
fn marks_focus_across_tags() {
    let mut s = state();
    add(&mut s, &[1, 2]);
    s.tag_window(w(1), Tags::single(4));
    s.mark(w(1), "mail");
    assert!(s.focus_mark("mail"));
    assert_eq!(s.focused(), Some(w(1)));
    assert_eq!(s.output(O1).unwrap().visible(), Tags::single(4));
    s.remove_window(w(1));
    assert!(!s.focus_mark("mail"));
}

#[test]
fn fullscreen_covers_output_and_floating_is_clamped() {
    let mut s = state();
    let half = Rect::new(0.0, 30.0, 1920.0, 1050.0); // a bar reserves 30 px
    s.set_output_geometry(O1, FULL, half, 1.5);
    add(&mut s, &[1, 2]);
    s.toggle_fullscreen(w(1));
    let p = place_of(&s, 1);
    assert_eq!(p.rect, FULL);
    assert_eq!(p.rect_px, PxRect::new(0, 0, 2880, 1620));
    assert!(p.z > place_of(&s, 2).z);
    s.set_floating(w(2), true);
    s.move_floating(w(2), Rect::new(5000.0, -900.0, 400.0, 300.0));
    let r = place_of(&s, 2).rect;
    assert!(
        r.x <= half.right() - 32.0 && r.bottom() >= half.y + 32.0,
        "{r:?}"
    );
}

#[test]
fn set_floating_keeps_tiled_rect_and_retiles_rest() {
    let mut s = state();
    add(&mut s, &[1, 2]);
    let before = place_of(&s, 2).rect;
    s.set_floating(w(2), true);
    assert_eq!(place_of(&s, 2).rect, before);
    assert_eq!(place_of(&s, 1).rect, FULL); // alone again: smart gaps
}

#[test]
fn monocle_shows_only_focused() {
    let mut s = state();
    s.set_layout(O1, 0, LayoutMode::Auto(Layout::Monocle));
    add(&mut s, &[1, 2, 3]);
    s.focus(w(2));
    assert_eq!(visible(&s), vec![2]);
    assert_eq!(place_of(&s, 1).rect, place_of(&s, 2).rect);
}

#[test]
fn swap_master_and_master_params() {
    let mut s = state();
    add(&mut s, &[1, 2, 3]);
    s.focus(w(3));
    s.swap_master();
    let ids: Vec<u64> = s.windows().iter().map(|x| x.id.0).collect();
    assert_eq!(ids, vec![3, 2, 1]);
    s.swap_master(); // focused is master: swap with the next
    assert_eq!(s.windows()[0].id, w(2));
    s.set_ratio(O1, 0.5);
    s.inc_master(O1, 1);
    assert_eq!(place_of(&s, 2).rect.w, 955.5); // (1914 * 0.5) - 1.5
    s.inc_master(O1, -5);
    assert_eq!(s.output(O1).unwrap().tags()[0].params.master_count, 0);
}

#[test]
fn move_to_output_and_unplug() {
    let mut s = state();
    let r2 = Rect::new(1920.0, 0.0, 1280.0, 1024.0);
    s.add_output(O2, "HDMI-A-1", r2, r2, 1.25);
    s.view(O2, Tags::single(2));
    add(&mut s, &[1]);
    assert_eq!(s.window(w(1)).unwrap().output, Some(O2));
    s.move_to_output(w(1), O1);
    let win = s.window(w(1)).unwrap();
    assert_eq!((win.output, win.tags), (Some(O1), Tags::single(0)));
    s.move_to_output(w(1), O2);
    s.remove_output(O2);
    assert_eq!(s.window(w(1)).unwrap().output, Some(O1));
    assert_eq!(s.window(w(1)).unwrap().tags, Tags::single(2));
}

#[test]
fn tree_mode_tracks_windows() {
    let mut s = state();
    s.set_layout(O1, 0, LayoutMode::Tree);
    add(&mut s, &[1, 2, 3]);
    let tree = |s: &State| s.output(O1).unwrap().tags()[0].tree().leaves();
    assert_eq!(tree(&s), vec![w(1), w(2), w(3)]);
    s.focus(w(1));
    assert!(s.move_dir(Dir::Right));
    assert_eq!(tree(&s), vec![w(2), w(1), w(3)]);
    s.set_floating(w(3), true);
    assert_eq!(tree(&s), vec![w(2), w(1)]);
    s.remove_window(w(2));
    assert_eq!(tree(&s), vec![w(1)]);
    assert_eq!(place_of(&s, 1).rect, FULL);
    s.tree_set_kind(rot_layout::ContainerKind::Tabbed);
    assert_eq!(s.headers().len(), 1);
}

#[test]
fn arrange_px_fills_offset_fractional_output() {
    let mut s = State::default();
    let g = Rect::new(1536.0, 0.0, 1706.0 + 2.0 / 3.0, 960.0);
    s.add_output(O2, "eDP-1", g, Rect::new(g.x, 32.0, g.w, g.h - 32.0), 1.5);
    let p = rot_layout::LayoutParams {
        gaps_inner: 0.0,
        gaps_outer: 0.0,
        ..Default::default()
    };
    s.set_params(O2, 0, p);
    for layout in [Layout::Grid, Layout::Spiral, Layout::CenteredMaster] {
        s.set_layout(O2, 0, LayoutMode::Auto(layout));
        for i in 0..7 {
            add(&mut s, &[i]);
            let ps = s.arrange();
            let sum: i64 = ps.iter().map(|p| p.rect_px.area()).sum();
            let area = snap(Rect::new(0.0, 32.0, g.w, g.h - 32.0), 1.5);
            assert_eq!(sum, area.area(), "{layout:?} n={}", i + 1);
        }
        for i in 0..7 {
            s.remove_window(w(i));
        }
    }
}

#[test]
fn floating_placement_and_snapping() {
    let area = Rect::new(0.0, 0.0, 1000.0, 800.0);
    let a = Rect::new(0.0, 0.0, 400.0, 300.0);
    let smart = place(Position::Smart, (400.0, 300.0), area, &[a], None);
    assert_eq!(smart, Rect::new(400.0, 0.0, 400.0, 300.0));
    let full = [
        a,
        a.offset(400.0, 0.0),
        a.offset(0.0, 300.0),
        a.offset(400.0, 300.0),
    ];
    let c = place(Position::Smart, (400.0, 300.0), area, &full, None);
    assert_eq!(c, Rect::new(128.0, 128.0, 400.0, 300.0)); // no room: cascade
    let p = place(
        Position::UnderPointer,
        (200.0, 200.0),
        area,
        &[],
        Some(Point { x: 990.0, y: 10.0 }),
    );
    assert_eq!(p, Rect::new(800.0, 0.0, 200.0, 200.0));
    let snapped = snap_floating(Rect::new(407.0, 693.0, 100.0, 100.0), &[area, a], 10.0);
    assert_eq!(snapped, Rect::new(400.0, 700.0, 100.0, 100.0));
}
