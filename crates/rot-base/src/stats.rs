//! Thread-local counters for budgets and tests.
//!
//! Always compiled in: a [`count`] is one non-atomic add on a thread-local,
//! so hot paths (shaping, measuring, painting) can count unconditionally.
//! Counters are per thread because every Rot UI runs on one thread; tests
//! on separate threads therefore never see each other's counts.
//!
//! The set of counters is closed ([`Stat`]), so there is nothing to look up
//! by name at run time and nothing to allocate.

use std::cell::Cell;

/// One named counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stat {
    /// A text run was shaped.
    Shape,
    /// A leaf widget was measured.
    Measure,
    /// A node was laid out (not answered from the constraint cache).
    LayoutNode,
    /// A node was painted.
    NodePaint,
    /// The event loop woke up.
    Wakeups,
    /// A top-level UI call found the shared environment already borrowed.
    EnvReentry,
    /// A `TextSystem` was created.
    TextSystems,
    /// Microseconds from an input event to the commit it caused (summed).
    InputToCommitUs,
    /// An image was resampled to a new size (one per image and size, then
    /// cached).
    ImageScale,
    /// Microseconds spent in layout (summed).
    LayoutUs,
    /// Microseconds spent in paint (summed).
    PaintUs,
}

impl Stat {
    /// Every counter, in declaration order.
    pub const ALL: [Stat; 11] = [
        Stat::Shape,
        Stat::Measure,
        Stat::LayoutNode,
        Stat::NodePaint,
        Stat::Wakeups,
        Stat::EnvReentry,
        Stat::TextSystems,
        Stat::InputToCommitUs,
        Stat::ImageScale,
        Stat::LayoutUs,
        Stat::PaintUs,
    ];

    /// The counter's name as printed in reports.
    pub const fn name(self) -> &'static str {
        match self {
            Stat::Shape => "shape",
            Stat::Measure => "measure",
            Stat::LayoutNode => "layout_node",
            Stat::NodePaint => "node_paint",
            Stat::Wakeups => "wakeups",
            Stat::EnvReentry => "env_reentry",
            Stat::TextSystems => "text_systems",
            Stat::InputToCommitUs => "input_to_commit_us",
            Stat::ImageScale => "image_scale",
            Stat::LayoutUs => "layout_us",
            Stat::PaintUs => "paint_us",
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

const N: usize = Stat::ALL.len();

thread_local! {
    static COUNTERS: [Cell<u64>; N] = const { [const { Cell::new(0) }; N] };
}

/// Add one to `s` on this thread.
pub fn count(s: Stat) {
    add(s, 1);
}

/// Add `n` to `s` on this thread (wrapping, so a counter never panics).
pub fn add(s: Stat, n: u64) {
    COUNTERS.with(|c| {
        if let Some(cell) = c.get(s.index()) {
            cell.set(cell.get().wrapping_add(n));
        }
    });
}

/// This thread's current value of `s`.
pub fn get(s: Stat) -> u64 {
    COUNTERS.with(|c| c.get(s.index()).map_or(0, Cell::get))
}

/// A copy of every counter on this thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    values: [u64; N],
}

impl Snapshot {
    pub fn get(&self, s: Stat) -> u64 {
        self.values.get(s.index()).copied().unwrap_or(0)
    }

    /// Counts since `earlier` (counters only grow, so this saturates at 0
    /// only after a [`reset`] in between).
    pub fn since(&self, earlier: &Snapshot) -> Snapshot {
        let mut values = [0; N];
        for ((v, a), b) in values.iter_mut().zip(&self.values).zip(&earlier.values) {
            *v = a.saturating_sub(*b);
        }
        Snapshot { values }
    }

    /// `name=value` for every non-zero counter, space separated.
    pub fn report(&self) -> String {
        let mut out = String::new();
        for s in Stat::ALL {
            let v = self.get(s);
            if v != 0 {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&format!("{}={v}", s.name()));
            }
        }
        out
    }
}

/// Copy every counter of this thread.
pub fn snapshot() -> Snapshot {
    let mut values = [0; N];
    COUNTERS.with(|c| {
        for (v, cell) in values.iter_mut().zip(c) {
            *v = cell.get();
        }
    });
    Snapshot { values }
}

/// Zero every counter of this thread.
pub fn reset() {
    COUNTERS.with(|c| c.iter().for_each(|cell| cell.set(0)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_snapshots_and_resets() {
        reset();
        count(Stat::Shape);
        add(Stat::Shape, 4);
        let a = snapshot();
        count(Stat::Measure);
        let d = snapshot().since(&a);
        assert_eq!(a.get(Stat::Shape), 5);
        assert_eq!(d.get(Stat::Shape), 0);
        assert_eq!(d.get(Stat::Measure), 1);
        assert_eq!(d.report(), "measure=1");
        reset();
        assert_eq!(get(Stat::Shape), 0);
    }

    #[test]
    fn counters_are_per_thread() {
        reset();
        count(Stat::Wakeups);
        let other = std::thread::spawn(|| get(Stat::Wakeups)).join();
        assert_eq!(other.ok(), Some(0));
        assert_eq!(get(Stat::Wakeups), 1);
    }

    #[test]
    fn every_stat_has_a_distinct_slot_and_name() {
        for (i, s) in Stat::ALL.iter().enumerate() {
            assert_eq!(s.index(), i, "ALL must be in declaration order");
        }
        let mut names: Vec<_> = Stat::ALL.iter().map(|s| s.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Stat::ALL.len());
    }
}
