use crate::field::Field;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    PlayPause,
    Stop,
    Next,
    Previous,
    SeekForward,
    SeekBack,
    SeekForwardLarge,
    SeekBackLarge,
    VolumeUp,
    VolumeDown,
    Mute,
    Shuffle,
    Repeat,
    PlayNow,
    Enqueue,
    PlayNext,
    ClearQueue,
    Remove,
    MoveUp,
    MoveDown,
    Rate(u8),
    EditTags,
    RenameFiles,
    Properties,
    Open,
    OpenFolder,
    SaveQueue,
    SaveSmart,
    ExportM3u,
    ExportCsv,
    ExportJson,
    ShowLibrary,
    ShowQueue,
    ToggleSidebar,
    ToggleFacets,
    ToggleMini,
    Statistics,
    Duplicates,
    MissingArt,
    MissingTags,
    PlexSignIn,
    PlexSignOut,
    PlexRadio,
    PlexSimilar,
    PlexDownload,
    PlexRefresh,
    Quality(usize),
    Column(Field),
    AddTo(usize),
    Find,
    Refresh,
    SelectAll,
    Copy,
    Preferences,
    Quit,
    DeleteList,
    Undo,
    Palette,
    JumpTo,
    OutputDevice,
    ToggleArtwork,
}

const NAMED: [(Command, &str); 57] = [
    (Command::PlayPause, "play_pause"),
    (Command::Undo, "undo"),
    (Command::Stop, "stop"),
    (Command::Next, "next"),
    (Command::Previous, "previous"),
    (Command::SeekForward, "seek_forward"),
    (Command::SeekBack, "seek_back"),
    (Command::SeekForwardLarge, "seek_forward_large"),
    (Command::SeekBackLarge, "seek_back_large"),
    (Command::VolumeUp, "volume_up"),
    (Command::VolumeDown, "volume_down"),
    (Command::Mute, "mute"),
    (Command::Shuffle, "shuffle"),
    (Command::Repeat, "repeat"),
    (Command::PlayNow, "play_now"),
    (Command::Enqueue, "enqueue"),
    (Command::PlayNext, "play_next"),
    (Command::ClearQueue, "clear_queue"),
    (Command::Remove, "remove"),
    (Command::MoveUp, "move_up"),
    (Command::MoveDown, "move_down"),
    (Command::EditTags, "edit_tags"),
    (Command::RenameFiles, "rename_files"),
    (Command::Properties, "properties"),
    (Command::Open, "open"),
    (Command::OpenFolder, "open_folder"),
    (Command::SaveQueue, "save_queue"),
    (Command::SaveSmart, "save_smart"),
    (Command::ExportM3u, "export_m3u"),
    (Command::ExportCsv, "export_csv"),
    (Command::ExportJson, "export_json"),
    (Command::ShowLibrary, "show_library"),
    (Command::ShowQueue, "show_queue"),
    (Command::ToggleSidebar, "toggle_sidebar"),
    (Command::ToggleFacets, "toggle_facets"),
    (Command::ToggleMini, "toggle_mini"),
    (Command::Statistics, "statistics"),
    (Command::Duplicates, "duplicates"),
    (Command::MissingArt, "missing_art"),
    (Command::MissingTags, "missing_tags"),
    (Command::PlexSignIn, "plex_sign_in"),
    (Command::PlexSignOut, "plex_sign_out"),
    (Command::PlexRadio, "plex_radio"),
    (Command::PlexSimilar, "plex_similar"),
    (Command::PlexDownload, "plex_download"),
    (Command::PlexRefresh, "plex_refresh"),
    (Command::Find, "find"),
    (Command::Refresh, "refresh"),
    (Command::SelectAll, "select_all"),
    (Command::Copy, "copy"),
    (Command::Preferences, "preferences"),
    (Command::Quit, "quit"),
    (Command::DeleteList, "delete_list"),
    (Command::Palette, "command_palette"),
    (Command::JumpTo, "jump_to"),
    (Command::OutputDevice, "output_device"),
    (Command::ToggleArtwork, "toggle_artwork"),
];

impl Command {
    pub fn parse(name: &str) -> Option<Command> {
        if let Some(c) = NAMED.iter().find(|(_, n)| *n == name) {
            return Some(c.0);
        }
        if name == "close" {
            return Some(Command::Quit);
        }
        if let Some(n) = name.strip_prefix("rate_") {
            return n.parse().ok().filter(|n| *n <= 5).map(Command::Rate);
        }
        if let Some(n) = name.strip_prefix("quality.") {
            return n.parse().ok().map(Command::Quality);
        }
        if let Some(n) = name.strip_prefix("addpl.") {
            return n.parse().ok().map(Command::AddTo);
        }
        if let Some(n) = name.strip_prefix("col.") {
            return n.parse().ok().and_then(Field::at).map(Command::Column);
        }
        None
    }

    pub fn name(self) -> String {
        match self {
            Command::Rate(n) => format!("rate_{n}"),
            Command::Quality(n) => format!("quality.{n}"),
            Command::Column(f) => format!("col.{}", f.index()),
            Command::AddTo(n) => format!("addpl.{n}"),
            other => NAMED
                .iter()
                .find(|(c, _)| *c == other)
                .map_or_else(String::new, |(_, n)| (*n).to_owned()),
        }
    }
}
