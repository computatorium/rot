//! Headless tests of the application-facing core API: change-only updates,
//! disabled subtrees, tagged dialogs, app menus and app clipboard reads,
//! theme changes repainting semantic tones.

use super::*;
use crate::tests::{Frame, px_of, ui_with};

#[test]
fn unchanged_updates_cause_no_damage_and_changes_do() {
    let mut l = None;
    let mut ui = ui_with(200.0, 80.0, 1.0, |ui| {
        let r = ui.root();
        l = Some(ui.add(r, Label::new("12 %"), Layout::default()));
    });
    let l = l.unwrap();
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    assert!(!ui.has_damage());
    assert!(!ui.update(l, |w| w.set_text("12 %")));
    assert!(!ui.has_damage(), "an equal value damages nothing");
    assert!(f.paint(&mut ui).is_empty());
    assert!(ui.update(l, |w| w.set_text("13 %")));
    let d = f.paint(&mut ui);
    assert!(!d.is_empty());
    let b = px_of(&ui, l);
    assert!(d.iter().all(|r| r.intersects(&b)), "only the label: {d:?}");
}

#[test]
fn disabled_subtrees_take_no_input_or_focus_and_paint_unfocused() {
    let (mut c, mut b, mut t) = (None, None, None);
    let mut ui = ui_with(300.0, 120.0, 1.0, |ui| {
        let r = ui.root();
        let row = ui.add(r, Container::new(), Layout::row());
        b = Some(ui.add(row, Button::new("Go"), Layout::default()));
        t = Some(ui.add(r, TextInput::new(), Layout::default()));
        c = Some(row);
    });
    let (c, b, t) = (c.unwrap(), b.unwrap(), t.unwrap());
    ui.set_focus(Some(b.id()));
    ui.set_disabled(c, true);
    assert!(ui.is_disabled(b));
    assert_eq!(ui.focused(), None, "focus leaves a disabled widget");
    while ui.next_event().is_some() {}
    let bb = ui.bounds(b).unwrap();
    ui.pointer_move(bb.x0 + 4.0, bb.y0 + 4.0);
    ui.pointer_button(BUTTON_LEFT, true, 0);
    ui.pointer_button(BUTTON_LEFT, false, 5);
    assert_eq!(ui.next_event(), None, "no click");
    ui.key(KeyPress::new(Key::Tab));
    assert_eq!(ui.focused(), Some(t.id()), "skipped in the focus chain");
    let a = ui.access_tree();
    assert!(a.iter().find(|n| n.id == b.id()).unwrap().access.disabled);
    // Disabled text uses the `unfocused` token (DESIGN §5).
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let muted = ui.theme().tokens.colors.unfocused;
    let p = px_of(&ui, b);
    let found = (p.y0..p.y1).any(|y| (p.x0..p.x1).any(|x| f.px(x, y) == muted));
    assert!(found, "text painted in the unfocused colour");
    ui.set_disabled(c, false);
    assert!(!ui.is_disabled(b));
}

#[test]
fn tagged_dialogs_hand_their_context_back_once() {
    #[derive(Debug, PartialEq)]
    struct Delete(Vec<u64>);
    let mut ui = Ui::new(&theme::builtin_tokens());
    let d = ui.open_dialog_tagged(
        DialogSpec::new("Delete", DialogBody::Text("Sure?".into())),
        Delete(vec![1, 2]),
    );
    let other = ui.open_dialog(DialogSpec::new("Q", DialogBody::Text("?".into())));
    assert_eq!(ui.dialog_tag::<Delete>(d), Some(&Delete(vec![1, 2])));
    assert_eq!(ui.take_dialog_tag::<u8>(d), None, "wrong type");
    assert_eq!(ui.take_dialog_tag::<Delete>(other), None);
    assert_eq!(ui.take_dialog_tag::<Delete>(d), Some(Delete(vec![1, 2])));
    assert_eq!(ui.take_dialog_tag::<Delete>(d), None);
    let d2 = ui.open_dialog_tagged(
        DialogSpec::new("X", DialogBody::Text("x".into())),
        Delete(vec![]),
    );
    ui.close_dialog(d2);
    assert_eq!(ui.dialog_tag::<Delete>(d2), None, "closing drops the tag");
}

#[test]
fn app_menus_and_app_pastes_reach_the_app_as_events() {
    let mut ui = ui_with(200.0, 100.0, 1.0, |_| {});
    let menu = Menu::new(vec![
        MenuItem::new("Copy", "edit.copy"),
        MenuItem::new("Paste", "edit.paste"),
    ]);
    ui.open_menu_at(Point::new(10.0, 10.0), menu, false);
    let reqs = ui.take_surface_requests();
    let Some(SurfaceRequest::OpenPopup { owner, .. }) = reqs.first() else {
        panic!("a popup request")
    };
    assert_eq!(*owner, ui.root());
    ui.popup_result(ui.root(), PopupResult::Chosen(vec![1]));
    assert_eq!(ui.next_event(), Some(Event::Command("edit.paste".into())));
    // Clipboard: requests without a helper widget; data nobody takes goes
    // to the app.
    ui.set_clipboard("hello");
    let root = ui.root();
    ui.paste_as(root, &["text/uri-list", "text/plain"]);
    let r = ui.take_requests();
    assert!(matches!(r[0], Request::SetClipboard(_)));
    assert!(
        matches!(&r[1], Request::PasteAs { target, mimes, .. } if *target == root && mimes[0] == "text/uri-list")
    );
    ui.paste_data(root, "text/uri-list".into(), b"file:///a".to_vec());
    assert_eq!(
        ui.next_event(),
        Some(Event::Pasted(
            root,
            "text/uri-list".into(),
            b"file:///a".to_vec()
        ))
    );
}

#[test]
fn theme_changes_repaint_semantic_tones_with_the_new_colours() {
    let mut l = None;
    let mut ui = ui_with(200.0, 60.0, 1.0, |ui| {
        let r = ui.root();
        l = Some(ui.add(
            r,
            Label::new("failed").tone(Tone::Urgent),
            Layout::default(),
        ));
    });
    let l = l.unwrap();
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let p = px_of(&ui, l);
    let has = |f: &Frame, c: Rgba| (p.y0..p.y1).any(|y| (p.x0..p.x1).any(|x| f.px(x, y) == c));
    let old = ui.theme().tokens.colors.urgent;
    assert!(has(&f, old));
    let mut t = theme::builtin_tokens();
    t.colors.urgent = Rgba::rgb(1, 200, 3);
    ui.set_tokens(&t);
    f.paint(&mut ui);
    assert!(has(&f, Rgba::rgb(1, 200, 3)), "new urgent colour");
    assert!(!has(&f, old), "nothing stale");
}

#[test]
fn text_fields_undo_and_follow_rebound_editing_keys() {
    let mut t = None;
    let mut ui = ui_with(300.0, 80.0, 1.0, |ui| {
        let r = ui.root();
        t = Some(ui.add(r, TextInput::new(), Layout::default()));
    });
    let t = t.unwrap();
    ui.set_focus(Some(t.id()));
    for c in ["a", "b", " ", "c"] {
        ui.key(KeyPress::text(c));
    }
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    ui.key(KeyPress::new(Key::Char('z')).with_mods(ctrl));
    assert_eq!(ui.get(t).unwrap().value(), "ab ");
    ui.key(KeyPress::new(Key::Char('y')).with_mods(ctrl));
    assert_eq!(ui.get(t).unwrap().value(), "ab c");
    // The app rebinds copy to Ctrl+K: Ctrl+C no longer copies, Ctrl+K does.
    let mut m = KeyMap::default();
    m.0.insert("copy".into(), "Ctrl+K".into());
    assert!(bind_keys(&mut ui, &m, &[]).is_empty());
    ui.key(KeyPress::new(Key::Char('a')).with_mods(ctrl));
    ui.take_requests();
    ui.key(KeyPress::new(Key::Char('c')).with_mods(ctrl));
    assert!(ui.take_requests().is_empty());
    ui.key(KeyPress::new(Key::Char('k')).with_mods(ctrl));
    assert!(matches!(ui.take_requests()[..], [Request::SetClipboard(_)]));
}
