pub mod about;
pub mod accessibility;
pub mod appearance;
pub mod bluetooth;
pub mod datetime;
pub mod defaults;
pub mod displays;
pub mod keyboard;
pub mod login;
pub mod mouse;
pub mod network;
pub mod nightlight;
pub mod notifications;
pub mod power;
pub mod printers;
pub mod privacy;
pub mod region;
pub mod sound;
pub mod updates;
pub mod users;
pub mod windows;

use crate::backends::alerts::AlertState;
use crate::backends::audio::AudioState;
use crate::backends::bluez::BtState;
use crate::backends::login::LoginState;
use crate::backends::mime::MimeState;
use crate::backends::nm::NetState;
use crate::backends::power::{Battery, Profiles};
use crate::backends::users::UsersState;
use crate::live::Feed;
use crate::model::{Choice, Page};
use crate::store::Env;

#[derive(Default)]
pub struct Data {
    pub palettes: Vec<Choice>,
    pub updates: Option<Result<rot_core::pacman::Recorded, String>>,
    pub timer: Option<Result<crate::sys::TimerState, String>>,
    pub news: Option<Result<Vec<updates::NewsItem>, String>>,
    pub about: Option<Result<about::About, String>>,
    pub time: Option<Result<crate::sys::TimeState, String>>,
    pub displays: Feed<displays::DisplayState>,

    pub displays_busy: bool,
    pub audio: Feed<AudioState>,
    pub net: Feed<NetState>,
    pub bt: Feed<BtState>,
    pub profiles: Feed<Profiles>,
    pub battery: Option<Battery>,
    pub mime: Feed<MimeState>,
    pub users: Feed<UsersState>,

    pub accounts: Option<bool>,
    pub login: Feed<LoginState>,
    pub region: Feed<rot_desktop::region::Region>,
    pub printers: Feed<rot_desktop::printers::Overview>,
    pub found: Vec<rot_desktop::printers::Found>,
    pub alerts: Feed<AlertState>,
}

pub fn build_all(env: &Env, data: &Data) -> Vec<Page> {
    let mut pages = vec![
        appearance::page(env, data),
        displays::page(&data.displays, data.displays_busy),
        sound::page(&data.audio),
        network::page(&data.net),
        bluetooth::page(&data.bt),
        power::page(&data.profiles, &data.battery),
        windows::page(),
        nightlight::page(),
        notifications::page(&data.alerts),
        accessibility::page(),
        keyboard::page(),
        region::page(&data.region),
        printers::page(&data.printers, &data.found),
        privacy::page(),
        mouse::page(),
        defaults::page(&data.mime),
        datetime::page(data),
        users::page(&data.users, data.accounts),
        login::page(&data.login),
        updates::page(data),
        about::page(data),
    ];
    let covered = crate::schemas::covered(&pages);
    pages.extend(crate::schemas::pages(&covered));
    pages.retain(|p| p.groups.iter().any(|g| !g.items.is_empty()));
    pages
}
