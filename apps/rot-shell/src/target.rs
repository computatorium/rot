//! What a pointer area of the shell stands for. The area's tag carries it,
//! so the app tells areas apart without keeping widget ids.

/// The meaning of one [`rot_ui::PointerArea`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// All tag buttons of a bar (scrolling switches tags).
    Tags,
    Clock,
    Volume,
    /// Tray item `index` of the model.
    Tray(usize),
    /// The notification card with this id.
    Card(u32),
}

/// Bits the kind takes at the top of a tag; the value fills the rest.
const KIND_SHIFT: u32 = 32;
const VALUE_MASK: u64 = (1 << KIND_SHIFT) - 1;

impl Target {
    pub fn tag(self) -> u64 {
        let (kind, value) = match self {
            Target::Tags => (0u64, 0u64),
            Target::Clock => (1, 0),
            Target::Volume => (2, 0),
            Target::Tray(i) => (3, i as u64 & VALUE_MASK),
            Target::Card(id) => (4, u64::from(id)),
        };
        kind << KIND_SHIFT | value
    }

    pub fn of(tag: u64) -> Option<Target> {
        let value = tag & VALUE_MASK;
        match tag >> KIND_SHIFT {
            0 => Some(Target::Tags),
            1 => Some(Target::Clock),
            2 => Some(Target::Volume),
            3 => usize::try_from(value).ok().map(Target::Tray),
            4 => u32::try_from(value).ok().map(Target::Card),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_target_survives_its_tag() {
        for t in [
            Target::Tags,
            Target::Clock,
            Target::Volume,
            Target::Tray(0),
            Target::Tray(63),
            Target::Card(1),
            Target::Card(u32::MAX),
        ] {
            assert_eq!(Target::of(t.tag()), Some(t));
        }
        assert_eq!(Target::of(9 << 32), None);
    }
}
