use crate::sys::{Control, VolumeAction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dim {
    Up,
    Down,
    Set(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum History {
    Toggle,
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Dnd,
    Volume(VolumeAction),
    Brightness(Dim),
    Media(Control),
    History(History),
    Session,
    Bindings,
    MicMute,
}
