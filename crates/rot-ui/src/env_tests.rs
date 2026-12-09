//! Headless tests of the shared environment: one text system per thread,
//! icons loaded off the UI thread, images scaled once, and a restyle of one
//! `Ui` reaching the others.

use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rot_base::stats::{self, Stat};

use super::*;
use crate::tests::Frame;

/// A 16×16 opaque green PNG.
fn png16() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, 16, 16);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().expect("header");
        let px: Vec<u8> = (0..16 * 16).flat_map(|_| [0, 200, 0, 255]).collect();
        w.write_image_data(&px).expect("data");
    }
    out
}

/// A directory with `name.png` holding [`png16`].
fn icon_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rot-ui-env-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    rot_sys::fsutil::atomic_write(&dir.join("green.png"), &png16(), 0o644).expect("png");
    dir
}

fn ui_with_icon(name: &str, size: f32) -> (Ui, Id<Icon>) {
    let mut ui = Ui::new(&theme::builtin_tokens());
    let root = ui.root();
    ui.set_layout(root, Layout::column().align(Align::Start));
    let icon = ui.add(root, Icon::named(name, size), Layout::default());
    ui.resize(64.0, 64.0, 1.0);
    (ui, icon)
}

/// Wait until `ui` has damage (an icon arrived), at most five seconds. The
/// loader thread signals `woken` through the wake hook after each job.
fn wait_for_damage(ui: &mut Ui, woken: &std::sync::mpsc::Receiver<()>) -> crate::geom::Damage {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let d = ui.take_damage();
        if !d.is_empty() || Instant::now() > end {
            return d;
        }
        let _ = woken.recv_timeout(Duration::from_secs(1));
    }
}

#[test]
fn popups_and_dialogs_share_one_text_system() {
    stats::reset();
    let main = Ui::new(&theme::builtin_tokens());
    let popup = main.new_like();
    let dialog = main.new_like();
    assert_eq!(stats::get(Stat::TextSystems), 1);
    assert!(Rc::ptr_eq(main.env(), popup.env()));
    assert!(Rc::ptr_eq(main.env(), dialog.env()));
    assert_eq!(stats::get(Stat::EnvReentry), 0);
}

#[test]
fn an_unseen_icon_loads_off_the_ui_thread_and_damages_its_widget() {
    stats::reset();
    let dir = icon_dir("async");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let rec = Arc::clone(&seen);
    let path = dir.join("green.png");
    let (woke, woken) = std::sync::mpsc::channel();
    crate::env::set_wake(move || {
        let _ = woke.send(());
    });
    let (mut ui, icon) = ui_with_icon("test-green", 16.0);
    ui.env().images.borrow_mut().set_resolver(move |name, _| {
        rec.lock()
            .expect("record")
            .push(std::thread::current().id());
        (name == "test-green").then(|| path.clone())
    });
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let icon_px = crate::tests::px_of(&ui, icon);
    let c = ui.theme().tokens.colors.background;
    let (cx, cy) = (icon_px.x0 + icon_px.w() / 2, icon_px.y0 + icon_px.h() / 2);
    assert_eq!(f.px(cx, cy), c, "the first paint shows no icon yet");

    let d = wait_for_damage(&mut ui, &woken);
    assert!(!d.is_empty(), "the arrival damaged the waiting widget");
    let me = std::thread::current().id();
    {
        let ids = seen.lock().expect("record");
        assert!(!ids.is_empty(), "the resolver ran");
        assert!(ids.iter().all(|t| *t != me), "never on the UI thread");
    }
    let mut p = Painter::new(&mut f.buf, 64, 64, PixelOrder::Rgba);
    ui.paint(&mut p, d.rects());
    assert_eq!(f.px(cx, cy), Rgba::rgb(0, 200, 0), "the image is painted");
    assert_eq!(stats::get(Stat::EnvReentry), 0);
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

#[test]
fn a_16px_png_shown_at_24px_is_scaled_once() {
    stats::reset();
    let img = Image::from_png(&png16()).expect("png");
    let mut ui = Ui::new(&theme::builtin_tokens());
    let root = ui.root();
    ui.set_layout(root, Layout::column().align(Align::Start));
    ui.add(root, Icon::image(img, 24.0), Layout::default());
    ui.resize(64.0, 64.0, 1.0);
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    ui.damage_all();
    f.paint(&mut ui);
    assert_eq!(stats::get(Stat::ImageScale), 1);
}

#[test]
fn set_tokens_on_one_ui_invalidates_the_others_at_their_next_layout() {
    let mut a = Ui::new(&theme::builtin_tokens());
    let mut b = a.new_like();
    b.resize(40.0, 40.0, 1.0);
    let mut f = Frame::new(&b);
    f.paint(&mut b);
    assert!(!b.has_damage() && b.take_damage().is_empty());

    let mut tokens = a.theme().tokens.clone();
    tokens.colors.background = Rgba::rgb(10, 20, 30);
    a.set_tokens(&tokens);
    let d = b.take_damage();
    assert!(!d.is_empty(), "the sibling repaints");
    let mut p = Painter::new(&mut f.buf, 40, 40, PixelOrder::Rgba);
    b.paint(&mut p, d.rects());
    assert_eq!(f.px(1, 1), Rgba::rgb(10, 20, 30));
    assert_eq!(b.theme().tokens.colors.background, Rgba::rgb(10, 20, 30));
}

#[test]
fn a_new_ui_with_other_tokens_restyles_the_environment() {
    let a = Ui::new(&theme::builtin_tokens());
    let mut tokens = a.theme().tokens.clone();
    tokens.colors.text = Rgba::rgb(1, 2, 3);
    let b = Ui::new(&tokens);
    assert!(Rc::ptr_eq(a.env(), b.env()));
    assert_eq!(a.theme().tokens.colors.text, Rgba::rgb(1, 2, 3));
}
