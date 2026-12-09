//! A global allocator wrapper that counts allocations per thread.
//!
//! Install it in a test binary:
//!
//! ```text
//! #[global_allocator]
//! static A: rot_base::CountingAlloc = rot_base::CountingAlloc;
//! let (n, _result) = rot_base::CountingAlloc::count_in(|| work());
//! assert_eq!(n, 0);
//! ```
//!
//! The counter is a `const`-initialised, destructor-free thread-local
//! `Cell`, so reading and bumping it never allocates and is safe at any
//! point of a thread's life, including inside the allocator itself.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

fn bump() {
    // `try_with`: the slot may be gone during thread teardown; skip then.
    let _ = ALLOCS.try_with(|c| c.set(c.get().wrapping_add(1)));
}

/// [`System`] with a per-thread count of `alloc`, `alloc_zeroed` and
/// `realloc` calls (frees are not counted).
pub struct CountingAlloc;

impl CountingAlloc {
    /// Allocations made by this thread so far.
    pub fn allocations() -> u64 {
        ALLOCS.try_with(Cell::get).unwrap_or(0)
    }

    /// Run `f` and return how many allocations this thread made meanwhile.
    pub fn count_in<R>(f: impl FnOnce() -> R) -> (u64, R) {
        let before = Self::allocations();
        let r = f();
        (Self::allocations().wrapping_sub(before), r)
    }
}

// SAFETY: every method forwards to `System` with the caller's arguments
// unchanged, so `System`'s guarantees carry over; `bump` touches only a
// thread-local integer.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        bump();
        // SAFETY: caller upholds `GlobalAlloc::alloc`'s contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr`/`layout` come from a matching `alloc` of ours,
        // which was `System`'s.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        bump();
        // SAFETY: caller upholds `GlobalAlloc::alloc_zeroed`'s contract.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        bump();
        // SAFETY: caller upholds `GlobalAlloc::realloc`'s contract.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}
