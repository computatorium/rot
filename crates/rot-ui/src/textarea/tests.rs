//! Tests of the text area: editing and undo grouping, coordinates, the
//! line cache (unchanged lines are not reshaped), large files, wrapping,
//! shared buffers, IME, accessibility and exact pixels at scales 1 and 1.5.

use ropey::Rope;

use super::*;
use crate::geom::line_px;
use crate::tests::{Frame, ui_with};
use crate::theme::SynRole;
use crate::widget::Role;
use crate::widget::{Event, Key, KeyPress, Mods};
use crate::{Id, Layout, Ui};

fn ctrl(c: char) -> KeyPress {
    KeyPress::new(Key::Char(c)).with_mods(Mods {
        ctrl: true,
        ..Mods::default()
    })
}

fn area_ui(w: f32, h: f32, scale: f32, a: TextArea) -> (Ui, Id<TextArea>) {
    let mut id = None;
    let mut ui = ui_with(w, h, scale, |ui| {
        let r = ui.root();
        id = Some(ui.add(r, a, Layout::default().grow(1.0)));
    });
    let Some(id) = id else {
        unreachable!("added above")
    };
    ui.set_focus(Some(id.id()));
    (ui, id)
}

fn paint(ui: &mut Ui) {
    Frame::new(ui).paint(ui);
}

fn typed(ui: &mut Ui, s: &str) {
    for c in s.chars() {
        ui.key(KeyPress::text(&c.to_string()));
    }
}

fn text(ui: &Ui, id: Id<TextArea>) -> String {
    ui.get(id).map(TextArea::text).unwrap_or_default()
}

fn with<R>(ui: &mut Ui, id: Id<TextArea>, f: impl FnOnce(&mut TextArea) -> R) -> Option<R> {
    ui.get_mut(id).map(f)
}

fn events(ui: &mut Ui) -> Vec<Event> {
    std::iter::from_fn(|| ui.next_event()).collect()
}

fn bare(s: &str) -> TextArea {
    let mut a = TextArea::new();
    a.set_text(s);
    a
}

// ── editing and undo ────────────────────────────────────────────────────

#[test]
fn typing_groups_by_word_and_ctrl_z_undoes_one_group() {
    let (mut ui, id) = area_ui(400.0, 200.0, 1.0, TextArea::new());
    typed(&mut ui, "hello world");
    assert_eq!(text(&ui, id), "hello world");
    ui.key(ctrl('z'));
    assert_eq!(text(&ui, id), "hello ");
    ui.key(ctrl('z'));
    assert_eq!(text(&ui, id), "");
    let redo = KeyPress::new(Key::Char('z')).with_mods(Mods {
        ctrl: true,
        shift: true,
        ..Mods::default()
    });
    ui.key(redo);
    assert_eq!(text(&ui, id), "hello ");
    let evs = events(&mut ui);
    assert!(
        evs.iter()
            .any(|e| matches!(e, Event::Changed(w) if *w == id))
    );
    assert!(
        evs.iter()
            .any(|e| matches!(e, Event::SelectionChanged(w, 0) if *w == id))
    );
}

#[test]
fn a_group_of_edits_is_one_undo_step() {
    let mut a = bare("a a a");
    a.group(|t| {
        for r in [4..5, 2..3, 0..1] {
            t.edit(r, "bb");
        }
    });
    assert_eq!(a.text(), "bb bb bb");
    assert!(a.undo());
    assert_eq!(a.text(), "a a a");
    assert!(!a.can_undo(), "all three edits were one step");
    assert!(a.redo());
    assert_eq!(a.text(), "bb bb bb");
}

#[test]
fn the_modified_flag_follows_edits_undo_and_saving() {
    let mut a = bare("x");
    assert!(!a.is_modified(), "set_text counts as saved");
    a.edit(1..1, "y");
    assert!(a.is_modified());
    a.mark_saved();
    assert!(!a.is_modified());
    a.edit(0..0, "z");
    assert!(a.is_modified());
    a.undo();
    assert!(!a.is_modified());
    a.undo();
    assert!(a.is_modified());
    a.redo();
    assert!(!a.is_modified());
}

#[test]
fn programmatic_edits_keep_the_selection_on_its_text() {
    let mut a = bare("hello world");
    a.select(6..11);
    a.edit(0..0, ">> ");
    assert_eq!(a.selection(), 9..14);
    assert_eq!(a.selected_text(), "world");
    a.undo();
    assert_eq!(a.selection(), 6..11, "undo restores the selection");
}

#[test]
fn auto_close_completes_steps_over_wraps_and_erases_pairs() {
    let mut a = bare("").auto_close(true);
    a.type_text("(");
    assert_eq!((a.text().as_str(), a.caret()), ("()", 1));
    a.type_text(")");
    assert_eq!((a.text().as_str(), a.caret()), ("()", 2), "stepped over");
    a.set_text("");
    a.type_text("[");
    a.backspace(false);
    assert_eq!(a.text(), "", "the empty pair goes together");
    a.set_text("word");
    a.select(0..4);
    a.type_text("\"");
    assert_eq!(a.text(), "\"word\"");
    assert_eq!(a.selected_text(), "word", "the selection stays inside");
    // A quote after a letter is an apostrophe, not a pair.
    a.set_text("don");
    a.select(3..3);
    a.type_text("'");
    assert_eq!(a.text(), "don'");
}

#[test]
fn enter_keeps_the_indentation_and_opens_brackets() {
    let mut a = bare("    foo");
    a.select(7..7);
    a.newline();
    assert_eq!((a.text().as_str(), a.caret()), ("    foo\n    ", 12));
    a.set_text("{}");
    a.select(1..1);
    a.newline();
    assert_eq!(a.text(), "{\n    \n}");
    assert_eq!(a.caret(), 6, "the caret sits on the indented middle line");
    assert!(a.undo());
    assert_eq!(a.text(), "{}", "one step");
}

#[test]
fn tab_indents_lines_and_shift_tab_undoes_it() {
    let mut a = bare("ab");
    a.select(2..2);
    a.tab(false);
    assert_eq!(a.text(), "ab  ", "to the next stop");
    a.set_text("a\n\nb");
    a.select(0..4);
    a.tab(false);
    assert_eq!(a.text(), "    a\n\n    b", "blank lines stay blank");
    a.tab(true);
    assert_eq!(a.text(), "a\n\nb");
    a.undo();
    assert_eq!(a.text(), "    a\n\n    b");
    a.undo();
    assert_eq!(a.text(), "a\n\nb", "indenting was one step");
    let mut t = bare("a").insert_spaces(false);
    t.select(1..1);
    t.tab(false);
    assert_eq!(t.text(), "a\t");
}

#[test]
fn backspace_in_indentation_goes_back_a_tab_stop() {
    let mut a = bare("      x");
    a.select(6..6);
    a.backspace(false);
    assert_eq!(a.text(), "    x", "6 → 4 columns");
    a.backspace(false);
    assert_eq!(a.text(), "x");
}

#[test]
fn pasted_line_breaks_are_normalized() {
    let mut a = bare("");
    a.insert_text("a\r\nb\rc");
    assert_eq!(a.text(), "a\nb\nc");
    assert_eq!(a.line_count(), 3);
}

#[test]
fn read_only_refuses_edits_but_not_set_text() {
    let mut a = bare("x").read_only(true);
    assert!(!a.type_text("y"));
    assert!(!a.backspace(false));
    assert!(!a.newline());
    a.set_text("z");
    assert_eq!(a.text(), "z");
    assert!(a.ime_state().is_none());
}

// ── coordinates ─────────────────────────────────────────────────────────

#[test]
fn line_col_and_offset_at_agree_across_multibyte_text() {
    let a = bare("héllo\nwörld\n\nx");
    assert_eq!(a.line_col_of(0), (0, 0));
    assert_eq!(a.line_col_of("héllo\nwö".len()), (1, 2));
    assert_eq!(a.offset_at(1, 2), "héllo\nwö".len());
    assert_eq!(a.offset_at(2, 5), a.offset_at(2, 0), "an empty line clamps");
    assert_eq!(a.line_count(), 4);
    let mut b = bare("ab\ncd");
    b.select(4..4);
    assert_eq!(b.line_col(), (1, 1));
    assert_eq!(b.rope().to_string(), "ab\ncd");
    let r: Rope = b.rope();
    b.edit(0..0, "zz");
    assert_eq!(r.to_string(), "ab\ncd", "a snapshot ignores later edits");
}

// ── the line cache ──────────────────────────────────────────────────────

#[test]
fn unchanged_lines_are_not_reshaped_by_paints_or_edits() {
    let (mut ui, id) = area_ui(400.0, 300.0, 1.0, TextArea::new());
    with(&mut ui, id, |a| a.set_text("l0\nl1\nl2\nl3\n"));
    paint(&mut ui);
    let shaped = |ui: &Ui| ui.get(id).map_or(0, |a| a.shaped);
    let s0 = shaped(&ui);
    assert!(s0 >= 5, "five lines on screen: {s0}");
    for _ in 0..3 {
        with(&mut ui, id, |_| ());
        paint(&mut ui);
    }
    assert_eq!(shaped(&ui), s0, "repaints reshape nothing");
    // Typing at the end of line 2 reshapes that line only.
    with(&mut ui, id, |a| a.select(8..8));
    typed(&mut ui, "x");
    paint(&mut ui);
    assert_eq!(shaped(&ui), s0 + 1);
    // Breaking line 0 reshapes the two new lines; the rest moves down.
    with(&mut ui, id, |a| a.select(1..1));
    ui.key(KeyPress::new(Key::Enter));
    paint(&mut ui);
    assert_eq!(shaped(&ui), s0 + 3);
    assert_eq!(text(&ui, id), "l\n0\nl1\nl2x\nl3\n");
}

struct Blocks;

impl Highlighter for Blocks {
    fn edited(&mut self, _first_line: usize) {}

    fn spans(&mut self, rope: &Rope, line: usize) -> Vec<(Range<usize>, SynRole)> {
        let mut open = false;
        for l in 0..line {
            let t = rope.line(l).to_string();
            if open {
                open = !t.contains("*/");
            } else {
                open = t.contains("/*") && !t.contains("*/");
            }
        }
        let t = rope.line(line).to_string();
        let t = t.trim_end_matches(['\n', '\r']);
        if open || t.contains("/*") {
            vec![(0..t.len(), SynRole::Comment)]
        } else {
            Vec::new()
        }
    }
}

#[test]
fn a_changed_highlight_reshapes_only_lines_whose_spans_changed() {
    let (mut ui, id) = area_ui(400.0, 300.0, 1.0, TextArea::new());
    with(&mut ui, id, |a| {
        a.set_highlighter(Some(Box::new(Blocks)));
        a.set_text("a\n/*\nb\nc");
    });
    paint(&mut ui);
    let shaped = |ui: &Ui| ui.get(id).map_or(0, |a| a.shaped);
    let s0 = shaped(&ui);
    // Editing line 0: lines below keep their highlight, nothing else moves.
    with(&mut ui, id, |a| a.edit(0..1, "x"));
    paint(&mut ui);
    assert_eq!(shaped(&ui), s0 + 1);
    // Closing the comment opener changes lines 1..=3.
    with(&mut ui, id, |a| a.edit(2..4, "//"));
    paint(&mut ui);
    assert_eq!(shaped(&ui), s0 + 1 + 3);
    // Installing a highlighter later is noticed too.
    with(&mut ui, id, |a| a.set_highlighter(None));
    paint(&mut ui);
    assert_eq!(shaped(&ui), s0 + 4, "no spans before, none now");
}

#[test]
fn large_files_shape_only_the_visible_lines_and_jump_fast() {
    let (mut ui, id) = area_ui(500.0, 300.0, 1.0, TextArea::new().line_numbers(true));
    let big: String = (0..300_000)
        .map(|i| format!("fn line_{i}() {{}}\n"))
        .collect();
    with(&mut ui, id, |a| a.set_text(&big));
    paint(&mut ui);
    let (shaped, cached) = ui.get(id).map_or((0, 0), |a| (a.shaped, a.cache.len()));
    assert!(
        shaped < 80 && cached < 80,
        "shaped {shaped}, cached {cached}"
    );
    let at = with(&mut ui, id, |a| {
        let at = a.offset_at(250_000, 0);
        a.scroll_to(at, true);
        at
    })
    .unwrap_or(0);
    paint(&mut ui);
    let Some(a) = ui.get(id) else { return };
    assert!(a.visible.contains(&250_000), "{:?}", a.visible);
    assert!(
        a.shaped < 200,
        "a jump shapes the new view only: {}",
        a.shaped
    );
    assert_eq!(a.line_col_of(at), (250_000, 0));
    // The scrollbar thumb reflects the position within 300 000 lines.
    let t = a.vbar.map(|(strip, t)| (strip.h(), t.pos));
    assert!(t.is_some_and(|(h, pos)| pos > h / 2), "{t:?}");
}

#[test]
fn wrapped_lines_take_several_rows_and_vertical_moves_follow_them() {
    let (mut ui, id) = area_ui(220.0, 300.0, 1.0, TextArea::new().wrap(true));
    let long = "word ".repeat(60);
    with(&mut ui, id, |a| a.set_text(&format!("{long}\nend")));
    paint(&mut ui);
    let rows = ui
        .get(id)
        .and_then(|a| a.cache.get(&0).map(|l| l.rows))
        .unwrap_or(0);
    assert!(rows > 3, "{rows}");
    ui.key(KeyPress::new(Key::Down));
    let (c, line) = ui.get(id).map_or((0, 9), |a| (a.caret(), a.line_col().0));
    assert!(
        c > 5 && line == 0,
        "Down stays in the wrapped line: {c} {line}"
    );
    let n = ui.get(id).map_or(0, TextArea::len);
    ui.key(KeyPress::new(Key::End).with_mods(Mods {
        ctrl: true,
        ..Mods::default()
    }));
    assert_eq!(ui.get(id).map(TextArea::caret), Some(n));
}

#[test]
fn tabs_expand_to_the_tab_width_in_the_layout() {
    let (mut ui, id) = area_ui(400.0, 200.0, 1.0, TextArea::new().tab_width(4));
    with(&mut ui, id, |a| a.set_text("\tx\nabcdx"));
    paint(&mut ui);
    let Some(a) = ui.get(id) else { return };
    let (Some(l0), Some(l1)) = (a.cache.get(&0), a.cache.get(&1)) else {
        return;
    };
    assert_eq!(l0.disp, "    x");
    // `x` after a tab is as far right as the fifth column of the next line.
    let x0 = l0.layout.caret(l0.tabs.to_disp(1)).x;
    let x1 = l1.layout.caret(4).x;
    assert!((x0 - x1).abs() < 0.5, "{x0} vs {x1}");
}

// ── views, IME, accessibility ───────────────────────────────────────────

#[test]
fn shared_views_follow_each_other_and_share_undo() {
    let mut a = bare("hello");
    let mut b = a.share_buffer();
    a.edit(0..0, "XX");
    b.sync();
    assert_eq!(b.text(), "XXhello");
    b.select(7..7);
    a.edit(0..0, "YY");
    b.sync();
    assert_eq!(b.caret(), 9, "the other view's caret follows the text");
    assert!(b.undo(), "the history is shared");
    assert_eq!(a.text(), "XXhello");
    assert!(a.is_modified() && b.is_modified());
    a.mark_saved();
    assert!(!b.is_modified());
}

#[test]
fn the_input_method_sees_the_caret_line() {
    let mut a = bare("ab\ncdef");
    a.select(5..7);
    let s = a.ime_state();
    assert_eq!(
        s.map(|s| (s.text, s.caret, s.anchor)),
        Some(("cdef".to_string(), 4, 2))
    );
    // Composition text goes into the line as shaped; commit inserts it.
    let (mut ui, id) = area_ui(400.0, 200.0, 1.0, TextArea::new());
    with(&mut ui, id, |a| a.set_text("ab"));
    with(&mut ui, id, |a| a.select(2..2));
    ui.ime_input(crate::widget::Input::Preedit {
        text: "ん".into(),
        cursor: Some((3, 3)),
    });
    paint(&mut ui);
    let disp = ui
        .get(id)
        .and_then(|a| a.cache.get(&0).map(|l| l.disp.clone()));
    assert_eq!(disp.as_deref(), Some("abん"));
    assert_eq!(text(&ui, id), "ab", "composition is not text yet");
    ui.ime_input(crate::widget::Input::Commit("ん".into()));
    assert_eq!(text(&ui, id), "abん");
}

#[test]
fn accessibility_exports_the_visible_lines() {
    let (mut ui, id) = area_ui(300.0, 100.0, 1.0, TextArea::new().label("Notes"));
    let big: String = (0..1000).map(|i| format!("line {i}\n")).collect();
    with(&mut ui, id, |a| a.set_text(&big));
    paint(&mut ui);
    let tree = ui.access_tree();
    let n = tree.iter().find(|n| n.id == id.id());
    let acc = n.map(|n| n.access.clone());
    let acc = acc.unwrap_or_default();
    assert_eq!(acc.role, Role::MultilineTextInput);
    assert_eq!(acc.label.as_deref(), Some("Notes"));
    let v = acc.value.unwrap_or_default();
    assert!(v.starts_with("line 0\nline 1"), "{v:?}");
    assert!(v.len() < 400, "only what is on screen: {}", v.len());
}

// ── pixels ──────────────────────────────────────────────────────────────

#[test]
fn gutter_band_and_selection_are_exact_at_both_scales() {
    for scale in [1.0, 1.5] {
        let (mut ui, id) = area_ui(300.0, 160.0, scale, TextArea::new().line_numbers(true));
        with(&mut ui, id, |a| a.set_text("a\nb\nc"));
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let c = ui.theme().tokens.colors.clone();
        let m = ui.theme().metrics;
        let Some(a) = ui.get(id) else { return };
        let g = a.g.clone();
        let lh = crate::geom::px(a.lh() * scale, 1.0);
        let top = g.px(g.view_top);
        let inset = line_px(m.bevel, scale) + line_px(m.border, scale);
        assert_eq!(g.px(g.inner.y0), top);
        assert!(top >= inset, "the frame is outside the view");
        // Gutter: a tint of the editor background, left of the numbers.
        let gutter = c.sunken.mix(&c.text, 0.05);
        assert_eq!(f.px(g.px(g.inner.x0), top + 1), gutter, "scale {scale}");
        // Current-line band on row 0 at the right end, plain below.
        let x = g.px(g.clip_x1) - 2;
        assert_eq!(f.px(x, top + 1), c.sunken.mix(&c.text, 0.07));
        assert_eq!(f.px(x, top + lh + 1), c.sunken);
        // Selection: the inverted band starts at the text origin.
        with(&mut ui, id, |a| a.select(0..1));
        f.paint(&mut ui);
        assert_eq!(f.px(g.px(g.text_x0), top), c.selection, "scale {scale}");
        // Scrollbar track at the right edge.
        let sb = ui.theme().scrollbar.bg;
        assert_eq!(
            sb.map(|b| f.px(g.px(g.inner.x1) - 1, top + 1) == b),
            Some(true)
        );
    }
}
