//! Cache hits are allocation-free, counted with `CountingAlloc`.

use rot_base::CountingAlloc;
use rot_text::{TextStyle, TextSystem};
use rot_theme::Typography;

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

#[test]
fn cached_and_elided_hits_allocate_nothing_and_shape_nothing() {
    let mut ts = TextSystem::new();
    let st = TextStyle::ui(&Typography::default());
    if ts.layout("Hello", &st, None, 1.0).width() <= 0.0 {
        eprintln!("no usable system font; skipping");
        return;
    }
    let text = "A moderately long row label that will wrap and elide";
    let first = ts.layout_cached(text, &st, Some(120.0), 1.5);
    let elided = ts.layout_elided(text, &st, 90.0, 1.5, rot_text::Elide::End);
    let shapes = rot_base::stats::get(rot_base::stats::Stat::Shape);

    let (n, (again, elided_again)) = CountingAlloc::count_in(|| {
        let a = ts.layout_cached(text, &st, Some(120.0), 1.5);
        let b = ts.layout_elided(text, &st, 90.0, 1.5, rot_text::Elide::End);
        (a, b)
    });
    assert_eq!(n, 0, "cache hits allocated");
    assert_eq!(rot_base::stats::get(rot_base::stats::Stat::Shape), shapes);
    assert!(std::rc::Rc::ptr_eq(&first, &again));
    assert_eq!(elided.text_len(), elided_again.text_len());
}
