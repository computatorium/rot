use std::collections::BTreeSet;

use rot_ui::StatusReport as _;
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

    pub(super) fn open_devices(&mut self, ui: &mut Ui) {
        let Some(player) = &self.player else {
            return self.problem(ui, "The audio engine is not running.");
        };
        let devices = player.audio_devices();
        let items = devices
            .iter()
            .map(|d| QuickItem::new(d.description.as_str()).detail(d.name.as_str()))
            .collect();
        let current = self.cfg.playback.device.as_str();
        let at = devices
            .iter()
            .position(|d| d.name == current)
            .or_else(|| devices.iter().position(|d| d.name == "auto"));
        let spec = QuickPick::new("Output device", items)
            .selected(at)
            .action("Use")
            .spec();
        self.pending(ui, spec, Pending::Device(devices));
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
            Pending::Device(devices) => {
                let Some(d) = devices.get(at) else { return };
                let name = if d.name == "auto" {
                    ""
                } else {
                    d.name.as_str()
                };
                if let Err(e) = self.component.set("playback.device", name) {
                    return self.problem(ui, format!("Cannot save the setting: {e:#}"));
                }
                if let Some(p) = &self.player
                    && let Err(e) = p.set_option_text("audio-device", &d.name)
                {
                    self.problem(ui, e);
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
