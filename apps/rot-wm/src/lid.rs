use smithay::backend::input::{InputBackend, Switch, SwitchState, SwitchToggleEvent};
use tracing::info;

use crate::state::Rot;

const INTERNAL: [&str; 3] = ["eDP-", "LVDS-", "DSI-"];

pub fn is_internal(name: &str) -> bool {
    INTERNAL.iter().any(|p| name.starts_with(p))
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Lid {
    closed: bool,
    off: bool,
}

impl Lid {
    pub fn hides(&self, name: &str) -> bool {
        self.off && is_internal(name)
    }
}

impl Rot {
    pub fn on_lid<I: InputBackend>(&mut self, event: I::SwitchToggleEvent) {
        if event.switch() != Some(Switch::Lid) {
            return;
        }
        self.c.lid.closed = event.state() == SwitchState::On;
        self.lid_sync();
    }

    pub fn lid_sync(&mut self) {
        let external = self
            .c
            .outputs
            .iter()
            .any(|e| !is_internal(&e.output.name()));
        let off = self.c.lid.closed && external;
        if off == self.c.lid.off {
            return;
        }
        self.c.lid.off = off;
        info!(off, "internal panel follows the lid");
        crate::backend::udev::sync_enabled(self);
    }
}
