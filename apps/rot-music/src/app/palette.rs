use std::collections::BTreeSet;

use rot_ui::{QUICK_KEY, QuickItem, QuickPick, Ui};

use super::{Music, Pending};
use crate::cmd::Command;
use crate::library::values;

fn quoted(field: &str, value: &str) -> String {
    format!("{field}:\"{}\"", value.replace('"', " "))
}

impl Music {
    pub(super) fn open_palette(&mut self, ui: &mut Ui) {
        let (commands, items): (Vec<Command>, Vec<QuickItem>) = self
            .component
            .schema()
            .commands()
            .iter()
            .filter_map(|d| {
                let c = Command::parse(&d.name)?;
                let item = QuickItem::new(d.label.as_str()).detail(d.chord.as_str());
                Some((c, item))
            })
            .unzip();
        let spec = QuickPick::new("Command palette", items)
            .placeholder("Type a command")
            .action("Run")
            .spec();
        self.pending(ui, spec, Pending::Palette(commands));
    }

    pub(super) fn open_jump(&mut self, ui: &mut Ui) {
        let Some(c) = self.corpora.get(self.browse.corpus) else {
            return;
        };
        let mut artists: BTreeSet<&str> = BTreeSet::new();
        let mut albums: BTreeSet<(&str, &str)> = BTreeSet::new();
        for t in c.lib.tracks() {
            artists.extend(values(t.artist()).filter(|a| !a.is_empty()));
            let album = t.album();
            if !album.is_empty() {
                albums.insert((album, t.album_artist()));
            }
        }
        let mut items: Vec<QuickItem> = Vec::new();
        let mut queries: Vec<String> = Vec::new();
        for a in artists {
            items.push(QuickItem::new(a).detail("Artist"));
            queries.push(quoted("artist", a));
        }
        for (album, artist) in albums {
            items.push(QuickItem::new(album).detail(artist));
            queries.push(quoted("album", album));
        }
        let spec = QuickPick::new("Jump to artist or album", items)
            .placeholder("Type an artist or album")
            .spec();
        self.pending(ui, spec, Pending::Jump(queries));
    }

    pub(super) fn palette_done(&mut self, ui: &mut Ui, tag: &Pending, r: &rot_ui::DialogResult) {
        if !r.is(rot_ui::QUICK_OK) {
            return;
        }
        let Some(at) = r.index(QUICK_KEY) else { return };
        match tag {
            Pending::Palette(commands) => {
                if let Some(c) = commands.get(at).copied() {
                    self.command(ui, c);
                }
            }
            Pending::Jump(queries) => {
                if let Some(q) = queries.get(at).cloned() {
                    ui.update(self.ids.search, |s| s.set_value(q));
                    self.search_changed(ui);
                }
            }
            _ => {}
        }
    }
}
