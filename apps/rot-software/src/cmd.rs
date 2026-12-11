rot_ui::named! {
    pub enum Command {
        CheckUpdates = "check_updates",
        CleanCache = "clean-cache",
        Close = "close",
        Copy = "copy",
        Find = "find",
        Install = "install",
        Quit = "quit",
        Refresh = "refresh",
        Remove = "remove",
        SelectAll = "select_all",
        UpdateFirmware = "update-firmware",
        UpdateFlatpak = "update-flatpak",
        UpdateSystem = "update_system",
        ViewGroups = "view.groups",
        ViewInstalled = "view.installed",
        ViewSearch = "view.search",
        ViewUpdates = "view.updates",
    }
}
