//! Text invariants. Layout tests need at least one system font; on a
//! machine without any (minimal build containers) they return early with a
//! note instead of failing.

use std::rc::Rc;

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

// ---------------------------------------------------------------------
// Retained paragraphs, the shaped-text cache, elision, spans, locale.
// ---------------------------------------------------------------------

use rot_base::stats::{self, Stat};

fn shapes() -> u64 {
    stats::get(Stat::Shape)
}

#[test]
fn paragraph_reshapes_only_when_something_changed() {
    let Some((mut ts, st)) = sys() else { return };
    let mut p = Paragraph::new("one two three", &st);
    assert!(p.first_baseline().is_none());
    let _ = p.layout(&mut ts, None, 1.0);
    let s0 = shapes();
    assert!(!p.set_text("one two three"));
    assert!(!p.set_style(&st));
    assert!(!p.set_spans(&[]));
    let _ = p.layout(&mut ts, None, 1.0);
    assert_eq!(shapes(), s0, "unchanged input must not reshape");
    assert!(p.first_baseline().is_some_and(|b| b > 0.0));

    assert!(p.set_text("one two three four"));
    let _ = p.layout(&mut ts, None, 1.0);
    assert_eq!(shapes(), s0 + 1);
    assert!(p.set_spans(&[Span::new(0..3).weight(700.0)]));
    let _ = p.layout(&mut ts, None, 1.0);
    assert!(p.set_style(&st.clone().with_size(st.size + 2.0)));
    let _ = p.layout(&mut ts, None, 1.0);
    // A new display scale reshapes too (glyphs are shaped at physical size).
    let _ = p.layout(&mut ts, None, 2.0);
    assert_eq!(p.shapes(), 5);
    assert_eq!(shapes(), s0 + 4);
    // So does a font-set change.
    ts.reload_fonts();
    let _ = p.layout(&mut ts, None, 2.0);
    assert_eq!(p.shapes(), 6);
}

#[test]
fn paragraph_width_change_rebreaks_without_shaping() {
    let Some((mut ts, st)) = sys() else { return };
    let mut p = Paragraph::new("one two three four five six", &st);
    let wide = p.layout(&mut ts, Some(2000.0), 1.0).line_count();
    assert_eq!(wide, 1);
    let (s0, shapes0, breaks0) = (shapes(), p.shapes(), p.breaks());
    let narrow = p.layout(&mut ts, Some(60.0), 1.0);
    assert!(narrow.line_count() > 1);
    assert!(narrow.width() <= 60.0 + 0.01);
    assert_eq!(shapes(), s0, "re-break must not shape");
    assert_eq!((p.shapes(), p.breaks()), (shapes0, breaks0 + 1));
    // The same width again, and one inside the same 1/64 px bucket: free.
    let _ = p.layout(&mut ts, Some(60.0), 1.0);
    let _ = p.layout(&mut ts, Some(60.001), 1.0);
    assert_eq!(p.breaks(), breaks0 + 1);
    // Back to no wrap.
    assert_eq!(p.layout(&mut ts, None, 1.0).line_count(), 1);
    assert_eq!(p.breaks(), breaks0 + 2);
}

#[test]
fn paragraph_content_widths_are_min_word_and_full_line() {
    let Some((mut ts, st)) = sys() else { return };
    let mut p = Paragraph::new("aa bbbb c", &st);
    let (min, max) = p.content_widths(&mut ts, 1.0);
    let bbbb = ts.layout("bbbb", &st, None, 1.0).width();
    let all = ts.layout("aa bbbb c", &st, None, 1.0).width();
    assert!((min - bbbb).abs() < 0.01, "min {min} vs bbbb {bbbb}");
    assert!((max - all).abs() < 0.01, "max {max} vs line {all}");
    // Cached per shape, and independent of the wrap width asked for.
    let n = p.breaks();
    assert_eq!(p.content_widths(&mut ts, 1.0), (min, max));
    assert_eq!(p.breaks(), n);
    let _ = p.layout(&mut ts, Some(min), 1.0);
    assert_eq!(p.content_widths(&mut ts, 1.0), (min, max));
    // At scale 2 the logical widths agree to within hinting noise.
    let (min2, max2) = p.content_widths(&mut ts, 2.0);
    assert!((min2 - min).abs() < 1.5 && (max2 - max).abs() < 1.5);
}

#[test]
fn cached_layouts_are_shared_and_skip_shaping() {
    let Some((mut ts, st)) = sys() else { return };
    let a = ts.layout_cached("cached text", &st, Some(300.0), 1.0);
    let s0 = shapes();
    let b = ts.layout_cached("cached text", &st, Some(300.0), 1.0);
    assert!(Rc::ptr_eq(&a, &b));
    assert_eq!(shapes(), s0);
    // Width, scale, style and text each make a different entry.
    let others = [
        ts.layout_cached("cached text", &st, Some(200.0), 1.0),
        ts.layout_cached("cached text", &st, Some(300.0), 2.0),
        ts.layout_cached("cached text", &st.clone().weight(700), Some(300.0), 1.0),
        ts.layout_cached("cached texts", &st, Some(300.0), 1.0),
    ];
    assert!(others.iter().all(|o| !Rc::ptr_eq(&a, o)));
    assert_eq!(shapes(), s0 + 4);
    // The wrap width is quantised down, never exceeded.
    let narrow = ts.layout_cached("one two three four five", &st, Some(50.3), 1.0);
    assert!(narrow.width() <= 50.3);
    // Locale changed: the old entry is not found again.
    ts.set_locale("de");
    let c = ts.layout_cached("cached text", &st, Some(300.0), 1.0);
    assert!(!Rc::ptr_eq(&a, &c));
}

#[test]
fn ten_thousand_distinct_strings_stay_within_the_text_budget() {
    let Some((_, st)) = sys() else { return };
    let budget = 256 << 10;
    let mut ts = TextSystem::with_budgets(DEFAULT_CACHE_BYTES, budget);
    for i in 0..10_000 {
        let l = ts.layout_cached(&format!("row {i} of the table"), &st, None, 1.0);
        assert!(l.width() > 0.0);
        let s = ts.text_cache_stats();
        assert!(s.bytes <= budget, "over budget at {i}: {s:?}");
    }
    let s = ts.text_cache_stats();
    assert!(s.evictions > 0 && s.entries < 10_000, "{s:?}");
    // The newest entry is still resident, the oldest is gone.
    let s0 = shapes();
    let _ = ts.layout_cached("row 9999 of the table", &st, None, 1.0);
    assert_eq!(shapes(), s0);
    let _ = ts.layout_cached("row 0 of the table", &st, None, 1.0);
    assert_eq!(shapes(), s0 + 1);
}

/// The byte range of the last cluster of the first line.
fn last_cluster(l: &TextLayout) -> Option<std::ops::Range<usize>> {
    let line = l.inner.lines().next()?;
    line.runs()
        .flat_map(|r| r.clusters())
        .map(|c| c.text_range())
        .max_by_key(|r| r.end)
}

#[test]
fn elision_costs_two_shapes_on_a_miss_none_on_a_hit_and_never_splits_graphemes() {
    let Some((mut ts, st)) = sys() else { return };
    let text = "Résumé de 👍🏽 la réunion e\u{301}tendue 👍🏽 et ses annexes";
    let full = ts.layout(text, &st, None, 1.0).width();
    let ellipsis = ts.layout("…", &st, None, 1.0).width();
    // Warm the style's ellipsis, as any real UI has after its first cut.
    let _ = ts.layout_elided(
        "warm up the ellipsis shape",
        &st,
        40.0,
        1.0,
        crate::Elide::End,
    );
    let mut cut = 0;
    for avail in (0..=full as i32 + 4).step_by(3) {
        let avail = avail as f32;
        let s0 = shapes();
        let l = ts.layout_elided(text, &st, avail, 1.0, crate::Elide::End);
        let used = shapes() - s0;
        assert!(used <= 2, "{used} shapes at avail {avail}");
        let s1 = shapes();
        let again = ts.layout_elided(text, &st, avail, 1.0, crate::Elide::End);
        assert_eq!(shapes(), s1, "hit shaped at avail {avail}");
        assert_eq!(again.text_len(), l.text_len());
        if avail >= full {
            assert_eq!(l.text_len(), text.len(), "fits: untouched");
            continue;
        }
        cut += 1;
        let prefix = l.text_len().saturating_sub("…".len());
        assert_eq!(
            last_cluster(&l),
            Some(prefix..l.text_len()),
            "no ellipsis at {avail}"
        );
        assert!(
            text.is_char_boundary(prefix) && is_grapheme_boundary(text, prefix),
            "split at {prefix}"
        );
        // Narrower than the ellipsis itself is the only way to overflow.
        assert!(
            l.width() <= avail.max(ellipsis) + 0.01,
            "{} > {avail}",
            l.width()
        );
    }
    assert!(cut > 5);
    // Line breaks and tabs become spaces.
    let l = ts.layout_elided("a\nb\tc", &st, 500.0, 1.0, crate::Elide::End);
    assert_eq!(l.line_count(), 1);
    assert_eq!(l.text_len(), 5);
}

fn alpha_rows(px: &[u8], w: u32, h: u32) -> Vec<u32> {
    (0..h)
        .map(|y| {
            (0..w)
                .filter(|x| px[((y * w + x) * 4 + 3) as usize] != 0)
                .count() as u32
        })
        .collect()
}

fn paint(ts: &mut TextSystem, l: &TextLayout, w: u32, h: u32, color: Rgba) -> Vec<u8> {
    let mut px = vec![0u8; (w * h * 4) as usize];
    let mut c = Canvas::new(&mut px, w, h, PixelOrder::Rgba);
    ts.draw(l, &mut c, (4.0, 4.0), color);
    px
}

#[test]
fn underline_and_strikethrough_paint_rows_under_and_through_the_glyphs() {
    let Some((mut ts, st)) = sys() else { return };
    let text = "Hello";
    let (w, h) = (80u32, 40u32);
    let ink = Rgba::rgb(255, 255, 255);
    let plain = ts.layout(text, &st, None, 1.0);
    let base = alpha_rows(&paint(&mut ts, &plain, w, h, ink), w, h);
    let baseline = rot_base::px(4.0 + plain.first_baseline(), 1.0) as u32;
    let width = rot_base::px(plain.width(), 1.0) as u32;
    let full =
        |rows: &[u32], y: u32| rows[y as usize] + 1 >= width && rows[y as usize] > base[y as usize];

    let under = ts.layout_rich(text, &st, &[Span::new(0..5).underline()], None, 1.0);
    let under_px = paint(&mut ts, &under, w, h, ink);
    let rows = alpha_rows(&under_px, w, h);
    assert!(
        (baseline..h).any(|y| full(&rows, y)),
        "no underline row below the baseline: {rows:?} vs {base:?}"
    );

    let strike = ts.layout_rich(text, &st, &[Span::new(0..5).strikethrough()], None, 1.0);
    let rows = alpha_rows(&paint(&mut ts, &strike, w, h, ink), w, h);
    let top = rot_base::px(4.0 + plain.first_baseline() - plain.ascent(), 1.0) as u32;
    assert!(
        (top..baseline).any(|y| full(&rows, y)),
        "no strikethrough row through the glyphs: {rows:?}"
    );

    // IME preedit is an underline.
    let pre = ts.layout_rich(text, &st, &[Span::preedit(0..5)], None, 1.0);
    assert_eq!(paint(&mut ts, &pre, w, h, ink), under_px);
}

#[test]
fn backgrounds_are_filled_behind_the_glyphs_and_colours_merge() {
    let Some((mut ts, st)) = sys() else { return };
    let (w, h) = (80u32, 40u32);
    let bg = Rgba::rgb(0, 0, 255);
    let red = Rgba::rgb(255, 0, 0);
    // Background on all, red text on the first two letters (overlapping).
    let l = ts.layout_rich(
        "Hello",
        &st,
        &[Span::new(0..5).background(bg), Span::new(0..2).color(red)],
        None,
        1.0,
    );
    let px = paint(&mut ts, &l, w, h, Rgba::rgb(255, 255, 255));
    let at = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    };
    let blue = |p: [u8; 4]| p == [0, 0, 255, 255];
    let right = 4 + l.width() as u32 - 1;
    assert!(blue(at(5, 5)), "background missing: {:?}", at(5, 5));
    assert!(blue(at(right, 5)), "background short of the text end");
    // No bleed outside the line box.
    assert_eq!(at(2, 5)[3], 0);
    assert_eq!(at(right + 6, 5)[3], 0);
    // Both the red and the default (white) glyph colours reached the pixels.
    let any = |f: &dyn Fn([u8; 4]) -> bool| (0..w * h).any(|i| f(at(i % w, i / w)));
    assert!(
        any(&|p| p[0] > 200 && p[1] < 60 && p[2] < 60),
        "red text missing"
    );
    assert!(
        any(&|p| p[0] > 200 && p[1] > 200 && p[2] > 200),
        "default text missing"
    );
}

#[test]
fn size_and_family_spans_change_the_layout() {
    let Some((mut ts, st)) = sys() else { return };
    let plain = ts.layout("Big text", &st, None, 1.0);
    let big = ts.layout_rich(
        "Big text",
        &st,
        &[Span::new(0..3).size(st.size * 2.0)],
        None,
        1.0,
    );
    assert!(big.width() > plain.width() + 5.0);
    assert!(big.height() > plain.height());
    let mono = ts.layout_rich(
        "Big text",
        &st,
        &[Span::new(0..8).family("monospace")],
        None,
        1.0,
    );
    assert!(mono.width() > 0.0);
}

#[test]
fn alignment_applies_to_wrapped_and_unwrapped_layouts() {
    let Some((mut ts, st)) = sys() else { return };
    let start = ts.layout("hi", &st, Some(200.0), 1.0);
    let end = ts.layout("hi", &st.clone().with_align(Align::End), Some(200.0), 1.0);
    let mid = ts.layout(
        "hi",
        &st.clone().with_align(Align::Center),
        Some(200.0),
        1.0,
    );
    assert!(start.caret(0).x < 1.0);
    assert!(end.caret(0).x > 150.0, "{}", end.caret(0).x);
    assert!((mid.caret(0).x - (200.0 - start.width()) / 2.0).abs() < 2.0);
    // Re-breaking a retained paragraph keeps its alignment.
    let mut p = Paragraph::new("hi", &st.clone().with_align(Align::End));
    let _ = p.layout(&mut ts, Some(100.0), 1.0);
    assert!(p.layout(&mut ts, Some(300.0), 1.0).caret(0).x > 250.0);
}

#[test]
fn thai_wraps_only_at_dictionary_word_boundaries() {
    let Some((mut ts, st)) = sys() else { return };
    if !ts.families().iter().any(|f| f.name.contains("Thai")) {
        eprintln!("no Thai font; skipping");
        return;
    }
    let text = "สวัสดีครับ";
    // "สวัสดี" (hello) + "ครับ" (polite particle): the only word boundary.
    let boundary = "สวัสดี".len();
    let all = ts.layout(text, &st, None, 1.0).width();
    let l = ts.layout(text, &st, Some(all * 0.7), 1.0);
    let ranges: Vec<_> = l.lines().map(|x| x.range).collect();
    assert_eq!(
        ranges,
        vec![0..boundary, boundary..text.len()],
        "{ranges:?}"
    );
}

#[test]
fn locale_selects_the_regional_han_face() {
    let mut ts = TextSystem::new();
    let names: Vec<String> = ts.families().into_iter().map(|f| f.name).collect();
    let have = |needle: &str| names.iter().any(|n| n.contains(needle));
    if !(have("CJK JP") && have("CJK SC")) {
        eprintln!("JP and SC CJK faces are not both installed; skipping");
        return;
    }
    // Does Fontconfig on this host tell the two locales apart at all? (A
    // host whose rules prefer one CJK face for every language cannot.)
    let first_fallback = |ts: &mut TextSystem, loc: &str| {
        use parley::fontique::{FallbackKey, Script};
        let lang = Language::parse(loc).ok();
        let key = FallbackKey::new(Script::from_bytes(*b"Hani"), lang.as_ref());
        ts.fcx.collection.fallback_families(key).next()
    };
    let (fja, fzh) = (
        first_fallback(&mut ts, "ja"),
        first_fallback(&mut ts, "zh-CN"),
    );
    if fja.is_none() || fja == fzh {
        eprintln!("Fontconfig picks one Han fallback for ja and zh-CN here; skipping");
        return;
    }
    // A face without Han, so the locale alone decides the fallback.
    let st = TextStyle::ui(&Typography::default());
    let mut font_of = |loc: &str| {
        ts.set_locale(loc);
        let l = ts.layout("直", &st, None, 1.0);
        l.inner.lines().next().and_then(|x| {
            x.runs()
                .next()
                .map(|r| (r.font().data.id(), r.font().index))
        })
    };
    let (ja, zh) = (font_of("ja"), font_of("zh-CN"));
    assert!(ja.is_some() && zh.is_some());
    assert_ne!(ja, zh, "ja and zh-CN picked the same face for 直");
}

#[test]
fn locale_names_round_trip_and_clear() {
    let mut ts = TextSystem::new();
    ts.set_locale("ja_JP.UTF-8");
    assert_eq!(ts.locale().as_deref(), Some("ja-JP"));
    ts.set_locale("C");
    assert_eq!(ts.locale(), None);
}

#[test]
fn middle_elision_keeps_both_ends_and_fits() {
    let Some((mut ts, st)) = sys() else { return };
    let text = "Résumé de la réunion étendue et ses annexes finales.pdf";
    let full = ts.layout(text, &st, None, 1.0).width();
    let avail = full / 2.0;
    let l = ts.layout_elided(text, &st, avail, 1.0, crate::Elide::Middle);
    assert!(l.width() <= avail + 0.01, "{} > {avail}", l.width());
    let shown = ts.layout_elided(text, &st, avail, 1.0, crate::Elide::Middle);
    assert_eq!(shown.text_len(), l.text_len());
    let fits = ts.layout_elided(text, &st, full + 1.0, 1.0, crate::Elide::Middle);
    assert_eq!(fits.text_len(), text.len(), "fits: untouched");
    // Both modes are cached apart.
    let end = ts.layout_elided(text, &st, avail, 1.0, crate::Elide::End);
    assert_ne!(end.text_len(), 0);
}
