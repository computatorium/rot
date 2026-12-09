//! The pages, in sidebar order. Each page is one module that turns the
//! current state into a [`Page`] of plain data; the window and the search
//! only ever see that data.
//!
//! Categories the settings plan names but that have no backend yet are not
//! listed in the sidebar (no placeholder pages); each has a gap row.
//!
//! ROT-GAP(settings-users): Users (accounts, passwords, groups) needs a
//! privileged helper behind polkit.
//! ROT-GAP(settings-login): Login (greetd/tuigreet session, autologin)
//! needs a privileged, validated writer for /etc/greetd.
//! ROT-GAP(settings-storage): Storage (disks, mounts, usage) needs the
//! rot-storage views, which wait for the Explorer's table widgets.

pub mod about;
pub mod appearance;
pub mod bluetooth;
pub mod defaults;
pub mod displays;
pub mod keyboard;
pub mod network;
pub mod power;
pub mod sound;
pub mod updates;
pub mod windows;

use crate::backends::audio::AudioState;
use crate::backends::bluez::BtState;
use crate::backends::mime::MimeState;
use crate::backends::nm::NetState;
use crate::backends::power::{Battery, Profiles};
use crate::live::Feed;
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
    pub displays: Feed<displays::DisplayState>,
    /// An apply is in flight (or waiting for confirmation).
    pub displays_busy: bool,
    pub audio: Feed<AudioState>,
    pub net: Feed<NetState>,
    pub bt: Feed<BtState>,
    pub profiles: Feed<Profiles>,
    pub battery: Option<Battery>,
    pub mime: Feed<MimeState>,
}

/// Every page, in sidebar order, from the current files and data.
pub fn build_all(env: &Env, data: &Data) -> Vec<Page> {
    vec![
        appearance::page(env, data),
        displays::page(&data.displays, data.displays_busy),
        sound::page(&data.audio),
        network::page(&data.net),
        bluetooth::page(&data.bt),
        power::page(&data.profiles, &data.battery),
        windows::page(),
        keyboard::page(env),
        defaults::page(&data.mime),
        updates::page(data),
        about::page(data),
    ]
}
