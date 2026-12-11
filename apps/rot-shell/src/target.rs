#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Tags,
    Tasks,
    Clock,
    Volume,

    Tray(usize),

    Card(u32),
    Bar,
    Brightness,
    Media,
    Keyboard,
    Bell,
    Bluetooth,
    Capture,
    Launcher,
    Session,
    Network,
    Battery,
}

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
            Target::Tasks => (5, 0),
            Target::Bar => (6, 0),
            Target::Brightness => (7, 0),
            Target::Media => (8, 0),
            Target::Keyboard => (9, 0),
            Target::Bell => (10, 0),
            Target::Bluetooth => (11, 0),
            Target::Capture => (12, 0),
            Target::Launcher => (13, 0),
            Target::Session => (14, 0),
            Target::Network => (15, 0),
            Target::Battery => (16, 0),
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
            5 => Some(Target::Tasks),
            6 => Some(Target::Bar),
            7 => Some(Target::Brightness),
            8 => Some(Target::Media),
            9 => Some(Target::Keyboard),
            10 => Some(Target::Bell),
            11 => Some(Target::Bluetooth),
            12 => Some(Target::Capture),
            13 => Some(Target::Launcher),
            14 => Some(Target::Session),
            15 => Some(Target::Network),
            16 => Some(Target::Battery),
            _ => None,
        }
    }
}
