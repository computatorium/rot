use rot_ui::{Menu, MenuBar, MenuItem, MenuSpec, standard_menu_bar};

use crate::cmd::{Command, Param};
use crate::field::{FIELDS, Field};
use rot_plex::AUDIO_QUALITIES;

pub const PLAYBACK: usize = 3;

fn item(label: &str, c: Command) -> MenuItem {
    MenuItem::new(label, c.name())
}

pub fn columns(shown: &[Field]) -> Menu {
    Menu::new(
        FIELDS
            .iter()
            .map(|i| {
                MenuItem::new(i.title, Param::Column(i.field).name())
                    .checkable(shown.contains(&i.field))
            })
            .collect(),
    )
}

pub fn ratings() -> Menu {
    Menu::new(
        Command::RATINGS
            .iter()
            .zip(0..)
            .map(|(c, n)| {
                let label = if n == 0 {
                    "No rating".to_owned()
                } else {
                    format!("{n} {}", if n == 1 { "star" } else { "stars" })
                };
                MenuItem::new(label, *c)
            })
            .collect(),
    )
}

pub fn qualities(current: usize) -> Menu {
    Menu::new(
        AUDIO_QUALITIES
            .iter()
            .enumerate()
            .map(|(i, (_, label))| {
                MenuItem::new(*label, Param::Quality(i).name()).radio(1, i == current)
            })
            .collect(),
    )
}

pub fn playback(repeat: bool, shuffle: bool) -> Vec<MenuItem> {
    vec![
        item("Play or pause", Command::PlayPause),
        item("Stop", Command::Stop),
        item("Next", Command::Next),
        item("Previous", Command::Previous),
        MenuItem::separator(),
        item("Seek forward", Command::SeekForward),
        item("Seek back", Command::SeekBack),
        MenuItem::separator(),
        item("Volume up", Command::VolumeUp),
        item("Volume down", Command::VolumeDown),
        item("Mute", Command::Mute),
        item("Output device…", Command::OutputDevice),
        MenuItem::separator(),
        item("Shuffle", Command::Shuffle).checkable(shuffle),
        item("Repeat", Command::Repeat).checkable(repeat),
        MenuItem::separator(),
        item("Play selected", Command::PlayNow),
        item("Add selected to the queue", Command::Enqueue),
        item("Play selected next", Command::PlayNext),
        item("Clear the queue", Command::ClearQueue),
    ]
}

pub fn bar(
    shown: &[Field],
    quality: usize,
    facets: bool,
    artwork: bool,
    sidebar: bool,
    mini: bool,
) -> MenuBar {
    standard_menu_bar(MenuSpec {
        file: vec![
            item("Open files…", Command::Open),
            item("Open folder…", Command::OpenFolder),
            MenuItem::separator(),
            item("Save the queue as a playlist…", Command::SaveQueue),
            item("Save the search as a smart playlist…", Command::SaveSmart),
            item("Export as a playlist file…", Command::ExportM3u),
            item("Export the list as CSV…", Command::ExportCsv),
            item("Export the list as JSON…", Command::ExportJson),
            MenuItem::separator(),
            item("Properties", Command::Properties),
        ],
        edit: vec![
            item("Undo the last file change", Command::Undo),
            MenuItem::separator(),
            item("Select all", Command::SelectAll),
            item("Copy locations", Command::Copy),
            item("Find", Command::Find),
            MenuItem::separator(),
            MenuItem::submenu("Rate", ratings()),
            MenuItem::submenu_id("Add to playlist", "playlists", Menu::new(Vec::new())),
            item("Edit tags…", Command::EditTags),
            item("Rename and move files…", Command::RenameFiles),
            MenuItem::separator(),
            item("Remove from the queue", Command::Remove),
            item("Move up in the queue", Command::MoveUp),
            item("Move down in the queue", Command::MoveDown),
        ],
        view: vec![
            item("Library", Command::ShowLibrary),
            item("Queue", Command::ShowQueue),
            MenuItem::separator(),
            item("Sidebar", Command::ToggleSidebar).checkable(sidebar),
            item("Facet browser", Command::ToggleFacets).checkable(facets),
            item("Artwork grid", Command::ToggleArtwork).checkable(artwork),
            item("Mini player", Command::ToggleMini).checkable(mini),
            MenuItem::separator(),
            item("Jump to artist or album…", Command::JumpTo),
            item("Command palette…", Command::Palette),
            MenuItem::submenu_id("Columns", "columns", columns(shown)),
        ],
        menus: vec![
            ("Playback".to_owned(), playback(false, false)),
            (
                "Tools".to_owned(),
                vec![
                    item("Rescan the library", Command::Refresh),
                    MenuItem::separator(),
                    item("Library statistics", Command::Statistics),
                    item("Find duplicates", Command::Duplicates),
                    item("Tracks without artwork", Command::MissingArt),
                    item("Tracks with missing tags", Command::MissingTags),
                ],
            ),
            (
                "Ple&x".to_owned(),
                vec![
                    item("Sign in…", Command::PlexSignIn),
                    item("Sign out", Command::PlexSignOut),
                    MenuItem::separator(),
                    MenuItem::submenu_id("Streaming quality", "quality", qualities(quality)),
                    item("Refresh libraries", Command::PlexRefresh),
                    MenuItem::separator(),
                    item("Start a radio from the selection", Command::PlexRadio),
                    item("Queue sonically similar tracks", Command::PlexSimilar),
                    item("Download for offline listening", Command::PlexDownload),
                ],
            ),
        ],
        ..MenuSpec::default()
    })
}

pub fn track_menu() -> Menu {
    Menu::new(vec![
        item("Play", Command::PlayNow),
        item("Add to the queue", Command::Enqueue),
        item("Play next", Command::PlayNext),
        MenuItem::separator(),
        MenuItem::submenu("Rate", ratings()),
        MenuItem::submenu_id("Add to playlist", "playlists", Menu::new(Vec::new())),
        item("Edit tags…", Command::EditTags),
        item("Properties", Command::Properties),
        MenuItem::separator(),
        item("Start a radio", Command::PlexRadio),
        item("Download for offline listening", Command::PlexDownload),
    ])
}

pub fn queue_menu() -> Menu {
    Menu::new(vec![
        item("Play", Command::PlayNow),
        item("Move up", Command::MoveUp),
        item("Move down", Command::MoveDown),
        MenuItem::separator(),
        item("Remove", Command::Remove),
        item("Clear the queue", Command::ClearQueue),
    ])
}
