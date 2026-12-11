use std::thread;

use rot_desktop::audio::{self, Reader, event_kind, read_state};
use rot_ui::Waker;

use crate::live::Update;

pub use rot_desktop::audio::{AudioState, Device};

pub fn act(op: &crate::live::Op) -> Result<(), String> {
    use crate::live::Op;
    match op {
        Op::AudioDefault { id } => audio::set_default(*id),
        Op::AudioVolume { id, percent } => audio::set_volume(*id, *percent),
        Op::AudioMute { id, on } => audio::set_mute(*id, *on),
        _ => Ok(()),
    }
}

pub fn relevant(line: &str) -> bool {
    matches!(
        event_kind(line),
        Some("sink" | "source" | "sink-input" | "source-output" | "server")
    )
}

pub fn spawn(waker: Waker) -> Reader {
    let reader = Reader::spawn("rot-settings sound", read_state, move |st| {
        waker.send_latest("audio", Update::Audio(st.clone()))
    });
    let r = reader.clone();
    thread::spawn(move || {
        async_io::block_on(rot_desktop::audio::subscribe(
            "rot-settings",
            "sound live updates",
            || r.refresh(),
            relevant,
        ));
    });
    reader
}
