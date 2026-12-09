//! Text invariants. Layout tests need at least one system font; on a
//! machine without any (minimal build containers) they return early with a
//! note instead of failing.

use super::*;
use rot_theme::Typography;

fn sys() -> Option<(TextSystem, TextStyle)> {
    let mut ts = TextSystem::new();
    let st = TextStyle::ui(&Typography::default());
    if ts.layout("Hello", &st, None, 1.0).width() <= 0.0 {
        eprintln!("no usable system font; skipping layout test");
        return None;
    }
    Some((ts, st))
}

/// All grapheme boundaries of `s`, including 0 and len.
fn boundaries(s: &str) -> Vec<usize> {
    let mut v = vec![0];
    let mut i = 0;
    while i < s.len() {
        i = next_grapheme(s, i);
        v.push(i);
    }
    v
}

const SAMPLES: &[&str] = &[
    "Rot desktop",
    "漢字かな交じり文",
    "e\u{301}te\u{301} cafe\u{301}",
    "👩‍👩‍👧 ok 👍🏽",
    "مرحبا بالعالم",
    "abc مرحبا def",
];

#[test]
fn graphemes_keep_combining_marks_and_emoji_sequences() {
    assert_eq!(boundaries("e\u{301}x"), vec![0, 3, 4]);
    let fam = "👩‍👩‍👧";
    assert_eq!(boundaries(fam), vec![0, fam.len()]);
    assert_eq!(prev_grapheme("a👍🏽", "a👍🏽".len()), 1);
    assert_eq!(next_grapheme("漢字", 0), 3);
}

#[test]
fn words_step_over_separators() {
    let s = "hello,  wide world";
    assert_eq!(next_word(s, 0), 5);
    assert_eq!(next_word(s, 5), 12);
    assert_eq!(prev_word(s, s.len()), 13);
    assert_eq!(prev_word(s, 13), 8);
    assert_eq!(prev_word(s, 0), 0);
    assert_eq!(next_word(s, s.len()), s.len());
}

#[test]
fn caret_motion_visits_every_grapheme_boundary_ltr() {
    let Some((mut ts, st)) = sys() else { return };
    for s in &SAMPLES[..4] {
        for scale in [1.0, 1.25, 2.0] {
            let l = ts.layout(s, &st, None, scale);
            let mut seen = vec![0];
            let mut i = 0;
            for _ in 0..s.len() + 2 {
                let n = l.move_caret(i, Motion::Right);
                if n == i {
                    break;
                }
                seen.push(n);
                i = n;
            }
            assert_eq!(seen, boundaries(s), "{s:?} at scale {scale}");
        }
    }
}

#[test]
fn hit_test_round_trips_caret_positions() {
    let Some((mut ts, st)) = sys() else { return };
    for s in &SAMPLES[..4] {
        for scale in [1.0, 1.5] {
            let l = ts.layout(s, &st, None, scale);
            let b = boundaries(s);
            for &i in &b {
                let c = l.caret(i);
                assert!(c.h > 0.0, "{s:?}: caret {i} has no height");
                let hit = l.hit(c.x + 0.01, c.y + c.h / 2.0);
                assert_eq!(hit, i, "{s:?} at scale {scale}: caret {i} at x={}", c.x);
            }
            // Carets advance left to right in LTR text.
            let xs: Vec<f32> = b.iter().map(|&i| l.caret(i).x).collect();
            assert!(xs.windows(2).all(|w| w[0] < w[1]), "{s:?}: {xs:?}");
        }
    }
}

#[test]
fn rtl_text_moves_visually_and_hits_boundaries() {
    let Some((mut ts, st)) = sys() else { return };
    let s = SAMPLES[4];
    let l = ts.layout(s, &st, None, 1.0);
    assert!(l.is_rtl());
    let b = boundaries(s);
    // Logical start is at the right edge.
    assert!(l.caret(0).x > l.caret(s.len()).x);
    // Moving visually left from the start walks forward through the text.
    let mut i = 0;
    let mut seen = vec![0];
    for _ in 0..s.len() + 2 {
        let n = l.move_caret(i, Motion::Left);
        if n == i {
            break;
        }
        seen.push(n);
        i = n;
    }
    assert_eq!(seen, b);
    // Any point maps to a boundary.
    for x in (0..l.width() as i32).step_by(3) {
        let h = l.hit(x as f32, l.height() / 2.0);
        assert!(b.contains(&h), "hit {h} not a boundary");
    }
}

#[test]
fn mixed_direction_selection_has_geometry() {
    let Some((mut ts, st)) = sys() else { return };
    let s = SAMPLES[5];
    let l = ts.layout(s, &st, None, 1.0);
    let rects = l.selection_rects(0..s.len());
    assert!(!rects.is_empty());
    let total: f32 = rects.iter().map(|r| r.w).sum();
    assert!((total - l.width()).abs() < 1.0, "{total} vs {}", l.width());
    assert!(l.selection_rects(3..3).is_empty());
}

#[test]
fn wrapping_and_metrics() {
    let Some((mut ts, st)) = sys() else { return };
    let one = ts.layout("one two three four five six", &st, None, 1.0);
    assert_eq!(one.line_count(), 1);
    let wrapped = ts.layout(
        "one two three four five six",
        &st,
        Some(one.width() / 2.0),
        1.0,
    );
    assert!(wrapped.line_count() >= 2);
    assert!(wrapped.width() <= one.width() / 2.0 + 0.5);
    let lines: Vec<_> = wrapped.lines().collect();
    assert!(
        lines
            .windows(2)
            .all(|w| w[1].y >= w[0].y + w[0].height - 0.01)
    );
    assert!(one.ascent() > 0.0 && one.descent() > 0.0);
    // Empty text still has a line height (empty inputs keep their caret).
    let empty = ts.layout("", &st, None, 1.0);
    assert!(empty.height() > 0.0);
    // Physical layout scales; logical metrics stay put.
    let big = ts.layout("one two three four five six", &st, None, 2.0);
    assert!((big.width() - one.width()).abs() < 2.0);
}

#[test]
fn draw_paints_inside_clip_only_and_caches_glyphs() {
    let Some((mut ts, st)) = sys() else { return };
    let l = ts.layout("Rot ██ 漢", &st, None, 1.0);
    let (w, h) = (120u32, 30u32);
    let mut px = vec![0u8; (w * h * 4) as usize];
    {
        let mut c = Canvas::new(&mut px, w, h, PixelOrder::Bgra).with_clip((0, 0, 40, 30));
        ts.draw(&l, &mut c, (2.0, 2.0), Rgba::rgb(255, 0, 0));
    }
    let painted = |x0: u32, x1: u32| {
        (0..h).any(|y| (x0..x1).any(|x| px[((y * w + x) * 4 + 3) as usize] != 0))
    };
    assert!(painted(0, 40), "nothing drawn inside the clip");
    assert!(!painted(40, w), "drew outside the clip");
    // BGRA: red lands in byte 2.
    let red = (0..w * h).any(|i| px[(i * 4 + 2) as usize] > 0 && px[(i * 4) as usize] == 0);
    assert!(red);
    let before = ts.cache_stats();
    let mut c = Canvas::new(&mut px, w, h, PixelOrder::Rgba);
    ts.draw(&l, &mut c, (2.0, 2.0), Rgba::rgb(255, 0, 0));
    let after = ts.cache_stats();
    assert_eq!(after.entries, before.entries, "redraw must hit the cache");
    assert!(after.hits > before.hits);
}

#[test]
fn style_builders_set_one_face_and_features_override_by_tag() {
    let st = TextStyle::ui(&Typography::default())
        .family("Inter")
        .weight(700)
        .italic(true)
        .features(&[(*b"smcp", true), (*b"liga", false)])
        .features(&[(*b"smcp", false)]);
    assert_eq!(st.families, ["Inter"]);
    assert_eq!((st.weight, st.italic), (700.0, true));
    assert_eq!(st.features, [(*b"smcp", false), (*b"liga", false)]);
    // Features reach the shaper without breaking layout.
    if let Some((mut ts, _)) = sys() {
        assert!(ts.layout("Hello", &st, None, 1.0).width() > 0.0);
    }
}
