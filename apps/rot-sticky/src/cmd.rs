use rot_ui::Paper;

rot_ui::named! {
    pub enum Command {
        About = "about",
        Close = "close",
        DeleteNote = "delete_note",
        ExportRich = "export_rich",
        ExportText = "export_text",
        FormatBar = "format_bar",
        Help = "help",
        NewNote = "new_note",
        NotesList = "notes_list",
        PaperBlue = "paper_blue",
        PaperGreen = "paper_green",
        PaperGrey = "paper_grey",
        PaperPink = "paper_pink",
        PaperPurple = "paper_purple",
        PaperYellow = "paper_yellow",
        Preferences = "preferences",
        Quit = "quit",
        TranslucentNote = "translucent_note",
        UndoDelete = "undo_delete",
    }
}

impl Command {
    pub fn paper(self) -> Option<Paper> {
        let name = self.name().strip_prefix("paper_")?;
        Paper::ALL.into_iter().find(|p| p.as_str() == name)
    }
}
