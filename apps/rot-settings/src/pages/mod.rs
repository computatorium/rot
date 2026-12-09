//! The pages, in sidebar order. Each page is one module that turns the
//! current state into a [`Page`] of plain data; the window and the search
//! only ever see that data.
//!
//! Categories the settings plan names but that have no backend yet are not
//! listed in the sidebar (no placeholder pages); each has a gap row.
//!
//! ROT-GAP(settings-displays): Displays (outputs, mode, scale, transform,
//! position, VRR) needs `[[output]]` editing in wm.toml and an output list
//! over rot-wm IPC.
//! ROT-GAP(settings-sound): Sound (output/input devices, volume, per-app
//! streams) needs a PipeWire/WirePlumber client.
//! ROT-GAP(settings-network): Network (Wi-Fi, wired, VPN) needs a
//! NetworkManager D-Bus client.
//! ROT-GAP(settings-bluetooth): Bluetooth needs a BlueZ D-Bus client.
//! ROT-GAP(settings-power): Power (profiles, idle/lock timeouts, lid,
//! battery) needs power-profiles-daemon/logind clients and swayidle
//! configuration.
//! ROT-GAP(settings-users): Users (accounts, passwords, groups) needs a
//! privileged helper behind polkit.
//! ROT-GAP(settings-default-applications): Default applications needs
//! shared-mime-info/`mimeapps.list` editing.
//! ROT-GAP(settings-login): Login (greetd/tuigreet session, autologin)
//! needs a privileged, validated writer for /etc/greetd.
//! ROT-GAP(settings-storage): Storage (disks, mounts, usage) needs the
//! rot-storage views, which wait for the Explorer's table widgets.

pub mod about;
pub mod appearance;
pub mod keyboard;
pub mod updates;
pub mod windows;

use crate::model::{Choice, Page};
use crate::store::Env;

/// Data that costs a process or a file read to get; loaded when a page
/// opens and kept until it is refreshed.
#[derive(Default)]
pub struct Data {
    /// Palettes and imported schemes (read once at start).
    pub palettes: Vec<Choice>,
    pub updates: Option<Result<updates::Pending, String>>,
    pub timer: Option<Result<crate::sys::TimerState, String>>,
    pub news: Option<Result<Vec<updates::NewsItem>, String>>,
    pub about: Option<Result<about::About, String>>,
}

/// Every page, in sidebar order, from the current files and data.
pub fn build_all(env: &Env, data: &Data) -> Vec<Page> {
    vec![
        appearance::page(env, data),
        windows::page(),
        keyboard::page(env),
        updates::page(data),
        about::page(data),
    ]
}
