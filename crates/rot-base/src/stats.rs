use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stat {
    Shape,

    Measure,

    LayoutNode,

    NodePaint,

    Wakeups,

    EnvReentry,

    TextSystems,

    InputToCommitUs,

    ImageScale,

    LayoutUs,

    PaintUs,
}

impl Stat {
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

pub fn count(s: Stat) {
    add(s, 1);
}

pub fn add(s: Stat, n: u64) {
    COUNTERS.with(|c| {
        if let Some(cell) = c.get(s.index()) {
            cell.set(cell.get().wrapping_add(n));
        }
    });
}

pub fn get(s: Stat) -> u64 {
    COUNTERS.with(|c| c.get(s.index()).map_or(0, Cell::get))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    values: [u64; N],
}

impl Snapshot {
    pub fn get(&self, s: Stat) -> u64 {
        self.values.get(s.index()).copied().unwrap_or(0)
    }

    pub fn since(&self, earlier: &Snapshot) -> Snapshot {
        let mut values = [0; N];
        for ((v, a), b) in values.iter_mut().zip(&self.values).zip(&earlier.values) {
            *v = a.saturating_sub(*b);
        }
        Snapshot { values }
    }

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

pub fn snapshot() -> Snapshot {
    let mut values = [0; N];
    COUNTERS.with(|c| {
        for (v, cell) in values.iter_mut().zip(c) {
            *v = cell.get();
        }
    });
    Snapshot { values }
}

pub fn reset() {
    COUNTERS.with(|c| c.iter().for_each(|cell| cell.set(0)));
}
