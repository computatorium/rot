use crate::field::Field;

rot_ui::named! {
    pub enum Command {
        PlayPause = "play_pause",
        Undo = "undo",
        Stop = "stop",
        Next = "next",
        Previous = "previous",
        SeekForward = "seek_forward",
        SeekBack = "seek_back",
        SeekForwardLarge = "seek_forward_large",
        SeekBackLarge = "seek_back_large",
        VolumeUp = "volume_up",
        VolumeDown = "volume_down",
        Mute = "mute",
        Shuffle = "shuffle",
        Repeat = "repeat",
        PlayNow = "play_now",
        Enqueue = "enqueue",
        PlayNext = "play_next",
        ClearQueue = "clear_queue",
        Remove = "remove",
        MoveUp = "move_up",
        MoveDown = "move_down",
        EditTags = "edit_tags",
        RenameFiles = "rename_files",
        Properties = "properties",
        Open = "open",
        OpenFolder = "open_folder",
        SaveQueue = "save_queue",
        SaveSmart = "save_smart",
        ExportM3u = "export_m3u",
        ExportCsv = "export_csv",
        ExportJson = "export_json",
        ShowLibrary = "show_library",
        ShowQueue = "show_queue",
        ToggleSidebar = "toggle_sidebar",
        ToggleFacets = "toggle_facets",
        ToggleMini = "toggle_mini",
        Statistics = "statistics",
        Duplicates = "duplicates",
        MissingArt = "missing_art",
        MissingTags = "missing_tags",
        PlexSignIn = "plex_sign_in",
        PlexSignOut = "plex_sign_out",
        PlexRadio = "plex_radio",
        PlexSimilar = "plex_similar",
        PlexDownload = "plex_download",
        PlexRefresh = "plex_refresh",
        Find = "find",
        Refresh = "refresh",
        SelectAll = "select_all",
        Copy = "copy",
        Preferences = "preferences",
        Quit = "quit",
        DeleteList = "delete_list",
        Palette = "command_palette",
        JumpTo = "jump_to",
        OutputDevice = "output_device",
        ToggleArtwork = "toggle_artwork",
        Close = "close",
        Rate0 = "rate_0",
        Rate1 = "rate_1",
        Rate2 = "rate_2",
        Rate3 = "rate_3",
        Rate4 = "rate_4",
        Rate5 = "rate_5",
    }
}

impl Command {
    pub const RATINGS: [Command; 6] = [
        Command::Rate0,
        Command::Rate1,
        Command::Rate2,
        Command::Rate3,
        Command::Rate4,
        Command::Rate5,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    Quality(usize),
    Column(Field),
    AddTo(usize),
}

impl Param {
    pub fn parse(name: &str) -> Option<Param> {
        if let Some(n) = name.strip_prefix("quality.") {
            return n.parse().ok().map(Param::Quality);
        }
        if let Some(n) = name.strip_prefix("addpl.") {
            return n.parse().ok().map(Param::AddTo);
        }
        let n = name.strip_prefix("col.")?;
        n.parse().ok().and_then(Field::at).map(Param::Column)
    }

    pub fn name(self) -> String {
        match self {
            Param::Quality(n) => format!("quality.{n}"),
            Param::Column(f) => format!("col.{}", f.index()),
            Param::AddTo(n) => format!("addpl.{n}"),
        }
    }
}
