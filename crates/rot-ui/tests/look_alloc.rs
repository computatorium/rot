//! Cloning a `Look` never allocates, even with a per-instance face.

use rot_base::CountingAlloc;
use rot_text::TextStyle;
use rot_ui::{Look, LookOverride, Theme};

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

#[test]
fn cloning_a_look_with_a_face_override_allocates_nothing() {
    let theme = Theme::builtin();
    let face = TextStyle::ui(&theme.tokens.typography)
        .family("Some Family")
        .weight(300)
        .with_size(40.0);
    let mut look: Look = theme.button.clone();
    LookOverride::font(face).apply(&mut look);
    assert!(look.face.is_some());

    let (n, copy) = CountingAlloc::count_in(|| look.clone());
    assert_eq!(n, 0, "a Look clone shares the face");
    assert_eq!(copy, look);

    // Applying the same override again (every paint does) shares it too.
    let o = LookOverride::font(TextStyle::ui(&theme.tokens.typography));
    let (n, ()) = CountingAlloc::count_in(|| {
        let mut l = look.clone();
        o.apply(&mut l);
    });
    assert_eq!(n, 0);
}

#[test]
fn a_role_style_is_borrowed_not_built() {
    let theme = Theme::builtin();
    let look = theme.label.clone();
    let (n, size) = CountingAlloc::count_in(|| theme.text_style(&look).size);
    assert_eq!(n, 0);
    assert_eq!(size, theme.tokens.typography.ui_size_px);
}
