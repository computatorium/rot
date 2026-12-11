pub mod about;
pub mod accessibility;
pub mod appearance;
pub mod applications;
pub mod backup;
pub mod bluetooth;
pub mod catalog;
pub mod datetime;
pub mod defaults;
pub mod desktop;
pub mod displays;
pub mod keyboard;
pub mod login;
pub mod mouse;
pub mod network;
pub mod notifications;
pub mod power;
pub mod printers;
pub mod privacy;
pub mod region;
pub mod sound;
pub mod updates;
pub mod users;
pub mod wallpaper;

use crate::backends::alerts::AlertState;
use crate::backends::audio::AudioState;
use crate::backends::login::LoginState;
use crate::backends::mime::MimeState;
use crate::backends::nm::NetState;
use crate::backends::power::{Battery, Profiles};
use crate::backends::users::UsersState;
use crate::live::Feed;
use crate::model::Page;
use rot_desktop::bluez::BtState;

#[derive(Default)]
pub struct Data {
    pub updates: Option<Result<rot_core::pacman::Recorded, String>>,
    pub timer: Option<Result<rot_core::service::UnitState, String>>,
    pub news: Option<Result<Vec<rot_core::news::Item>, String>>,
    pub about: Option<Result<about::About, String>>,
    pub time: Option<Result<rot_desktop::datetime::TimeState, String>>,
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
    pub firewall: Option<Result<rot_core::service::UnitState, String>>,
    pub wallpaper: wallpaper::Preview,
}

pub use catalog::of as catalog;

pub struct Slot {
    pub id: &'static str,
    pub icon: &'static str,
}

pub struct Section {
    pub title: &'static str,
    pub slots: &'static [Slot],
}

const fn slot(id: &'static str, icon: &'static str) -> Slot {
    Slot { id, icon }
}

pub const SECTIONS: &[Section] = &[
    Section {
        title: "Connectivity",
        slots: &[
            slot(network::ID, "network-wireless;preferences-system-network"),
            slot(
                bluetooth::ID,
                "preferences-system-bluetooth;bluetooth;network-bluetooth",
            ),
        ],
    },
    Section {
        title: "Device",
        slots: &[
            slot(
                displays::ID,
                "preferences-desktop-display;video-display;computer",
            ),
            slot(
                sound::ID,
                "audio-volume-high;preferences-desktop-sound;multimedia-volume-control",
            ),
            slot(
                power::ID,
                "preferences-system-power;battery;system-shutdown",
            ),
            slot(
                keyboard::ID,
                "preferences-desktop-keyboard;input-keyboard;keyboard",
            ),
            slot(
                mouse::ID,
                "preferences-desktop-peripherals;input-mouse;mouse",
            ),
            slot(printers::ID, "printer;preferences-devices-printer"),
        ],
    },
    Section {
        title: "Personal",
        slots: &[
            slot(
                appearance::ID,
                "preferences-desktop-theme;preferences-desktop-color;applications-graphics",
            ),
            slot(
                desktop::ID,
                "preferences-desktop;user-desktop;preferences-system-windows",
            ),
            slot(
                notifications::ID,
                "preferences-system-notifications;notification;dialog-information",
            ),
            slot(
                wallpaper::ID,
                "preferences-desktop-wallpaper;image-x-generic;folder-pictures",
            ),
            slot(
                accessibility::ID,
                "preferences-desktop-accessibility;accessibility;org.gnome.Settings-accessibility",
            ),
        ],
    },
    Section {
        title: "Accounts & security",
        slots: &[
            slot(users::ID, "system-users;user-info;avatar-default"),
            slot(
                privacy::ID,
                "preferences-system-privacy;security-high;dialog-password",
            ),
        ],
    },
    Section {
        title: "System",
        slots: &[
            slot(
                datetime::ID,
                "preferences-system-time;appointment-new;x-office-calendar",
            ),
            slot(
                region::ID,
                "preferences-desktop-locale;preferences-desktop-language;preferences-desktop-keyboard",
            ),
            slot(
                updates::ID,
                "system-software-update;software-update-available;view-refresh",
            ),
            slot(backup::ID, "drive-harddisk;folder-backup;document-save"),
            slot(
                defaults::ID,
                "preferences-desktop-default-applications;preferences-system;application-default-icon",
            ),
            slot(about::ID, "help-about;dialog-information;computer"),
        ],
    },
    Section {
        title: "Applications",
        slots: &[slot(
            applications::ID,
            "applications-other;preferences-other;view-app-grid-symbolic",
        )],
    },
];

fn placed(id: &str) -> bool {
    SECTIONS.iter().flat_map(|s| s.slots).any(|sl| sl.id == id)
}

pub fn build_all(data: &Data) -> Vec<Page> {
    let mut users = users::page(&data.users, data.accounts, &data.login);
    users.groups.retain(|g| !g.items.is_empty());
    let mut pages = vec![
        appearance::page(),
        displays::page(&data.displays, data.displays_busy),
        sound::page(&data.audio),
        network::page(&data.net),
        bluetooth::page(&data.bt),
        power::page(&data.profiles, &data.battery),
        desktop::page(),
        wallpaper::page(&data.wallpaper),
        notifications::page(&data.alerts),
        accessibility::page(),
        keyboard::page(),
        region::page(&data.region),
        printers::page(&data.printers, &data.found),
        privacy::page(&data.firewall),
        mouse::page(),
        defaults::page(&data.mime),
        backup::page(),
        datetime::page(data),
        users,
        updates::page(data),
        about::page(data),
    ];
    let covered = crate::schemas::covered(&pages);
    pages.extend(crate::schemas::pages(&covered));
    pages.retain(|p| p.groups.iter().any(|g| !g.items.is_empty()));
    let apps = applications::page(
        &pages
            .iter()
            .filter(|p| !placed(p.id))
            .collect::<Vec<&Page>>(),
    );
    pages.push(apps);
    let mut ordered = Vec::with_capacity(pages.len());
    for slot in SECTIONS.iter().flat_map(|s| s.slots) {
        if let Some(i) = pages.iter().position(|p| p.id == slot.id) {
            ordered.push(pages.remove(i));
        }
    }
    ordered.extend(pages);
    ordered
}

pub struct Sidebar {
    pub titles: Vec<&'static str>,
    pub icons: Vec<&'static str>,
    pub heads: Vec<(usize, &'static str)>,
    pub visible: Vec<usize>,
}

pub fn sidebar(pages: &[Page]) -> Sidebar {
    let icon_of = |id: &str| {
        SECTIONS
            .iter()
            .flat_map(|s| s.slots)
            .find(|sl| sl.id == id)
            .map(|sl| sl.icon)
    };
    let heads = SECTIONS
        .iter()
        .filter_map(|s| {
            let first = pages
                .iter()
                .position(|p| s.slots.iter().any(|sl| sl.id == p.id))?;
            Some((first, s.title))
        })
        .collect();
    Sidebar {
        titles: pages.iter().map(|p| p.title).collect(),
        icons: pages
            .iter()
            .map(|p| icon_of(p.id).unwrap_or_default())
            .collect(),
        heads,
        visible: pages
            .iter()
            .enumerate()
            .filter(|(_, p)| placed(p.id))
            .map(|(i, _)| i)
            .collect(),
    }
}
