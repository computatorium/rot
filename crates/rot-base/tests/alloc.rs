//! Allocation-free guarantees, counted with `CountingAlloc`.

use rot_base::{Bounds, CountingAlloc, Damage, Lru, PxRect, snap};

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

#[test]
fn counting_alloc_sees_allocations() {
    let (n, v) = CountingAlloc::count_in(|| vec![1u8; 64]);
    assert!(n >= 1);
    drop(v);
}

#[test]
fn lru_get_and_peek_do_not_allocate() {
    let mut c: Lru<u32, u64> = Lru::new(1 << 20);
    for k in 0..500u32 {
        assert!(c.insert(k, u64::from(k), 100));
    }
    let (n, hits) = CountingAlloc::count_in(|| {
        let mut hits = 0u32;
        for round in 0..20u32 {
            for k in (0..500u32).rev() {
                // Hits, misses, recency touches in both directions.
                if c.get(&(k + round % 3)).is_some() {
                    hits += 1;
                }
                if c.peek(&k).is_some() {
                    hits += 1;
                }
            }
        }
        hits
    });
    assert!(hits > 0);
    assert_eq!(n, 0, "Lru::get/peek allocated");
}

#[test]
fn damage_and_units_do_not_allocate() {
    let (n, d) = CountingAlloc::count_in(|| {
        let mut d = Damage::default();
        for i in 0..100 {
            d.add(PxRect::new(i * 7, 0, i * 7 + 5, 5));
            d.add(snap(Bounds::new(0.3, 0.3, 10.7 + i as f32, 9.1), 1.5));
        }
        let mut dst = Damage::default();
        d.clip_to(PxRect::new(0, 0, 400, 400));
        d.take_into(&mut dst);
        dst
    });
    assert_eq!(n, 0, "Damage allocated");
    assert!(!d.is_empty());
}
