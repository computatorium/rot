use rot_plex::{MediaKind, Metadata, Stream, StreamKind, VIDEO_QUALITIES};
use rot_ui::{
    Align, Button, ButtonStyle, ComboBox, Container, Icon, IconGrid, Id, Image, Label, Layout,
    Metrics, Space, TextRole, Tone, Ui, WidgetId,
};

use super::{Media, role};
use crate::models::PosterModel;

pub const NO_STREAM: u64 = 0;

pub struct PlexIds {
    pub page: Id<Container>,
    pub back: Id<Button>,
    pub crumb: Id<Label>,
    pub quality: Id<ComboBox>,
    pub home: Id<Container>,
    pub resume_row: Id<Container>,
    pub resume: Id<IconGrid<PosterModel>>,
    pub added_row: Id<Container>,
    pub added: Id<IconGrid<PosterModel>>,
    pub grid: Id<IconGrid<PosterModel>>,
    pub detail: Id<Container>,
    pub art: Id<Icon>,
    pub title: Id<Label>,
    pub meta: Id<Label>,
    pub summary: Id<Label>,
    pub play: Id<Button>,
    pub start_over: Id<Button>,
    pub open: Id<Button>,
    pub watched: Id<Button>,
    pub audio_row: Id<Container>,
    pub audio: Id<ComboBox>,
    pub subs_row: Id<Container>,
    pub subs: Id<ComboBox>,
}

fn poster_grid(m: &Metrics) -> IconGrid<PosterModel> {
    IconGrid::new(PosterModel::default()).icon_size(m.icon_xl3)
}

fn pair(ui: &mut Ui, parent: WidgetId, caption: &str) -> (Id<Container>, Id<ComboBox>) {
    let row = ui.add(
        parent,
        Container::new(),
        Layout::column().gap(Space::Xs).align(Align::Stretch),
    );
    ui.add(
        row,
        Label::new(caption).tone(Tone::Muted),
        Layout::default(),
    );
    let combo = ui.add(
        row,
        ComboBox::new(Vec::<String>::new(), None),
        Layout::default(),
    );
    (row, combo)
}

fn hub(
    ui: &mut Ui,
    parent: WidgetId,
    caption: &str,
    m: &Metrics,
) -> (Id<Container>, Id<IconGrid<PosterModel>>) {
    let row = ui.add(
        parent,
        Container::new(),
        Layout::column().align(Align::Stretch).grow(1.0),
    );
    let heading = ui.add(row, Label::new(caption), Layout::default().pad(Space::Sm));
    role(ui, heading, TextRole::Title);
    let grid = ui.add(row, poster_grid(m), Layout::default().grow(1.0));
    (row, grid)
}

pub fn build(ui: &mut Ui, area: WidgetId, quality: usize) -> PlexIds {
    let m = ui.theme().metrics;
    let page = ui.add(
        area,
        Container::with_background(),
        Layout::column().align(Align::Stretch).grow(1.0),
    );
    let header = ui.add(
        page,
        Container::new(),
        Layout::row()
            .gap(Space::Sm)
            .pad(Space::Sm)
            .align(Align::Center),
    );
    let back = ui.add(
        header,
        Button::icon("go-previous").tooltip("Back"),
        Layout::default(),
    );
    let crumb = ui.add(header, Label::new(""), Layout::default().grow(1.0));
    role(ui, crumb, TextRole::Title);
    let quality = ui.add(
        header,
        ComboBox::new(VIDEO_QUALITIES.iter().map(|q| q.label), Some(quality)),
        Layout::default(),
    );
    let body = ui.add(
        page,
        Container::new(),
        Layout::row().align(Align::Stretch).grow(1.0),
    );
    let main = ui.add(body, Container::new(), Layout::overlay().grow(1.0));
    let home = ui.add(
        main,
        Container::new(),
        Layout::column().align(Align::Stretch).grow(1.0),
    );
    let (resume_row, resume) = hub(ui, home.into(), "Continue watching", &m);
    let (added_row, added) = hub(ui, home.into(), "Recently added", &m);
    let grid = ui.add(main, poster_grid(&m), Layout::default().grow(1.0));
    let detail = ui.add(
        body,
        Container::new(),
        Layout::column()
            .gap(Space::Sm)
            .pad(Space::Md)
            .align(Align::Stretch)
            .width(m.sidebar_w),
    );
    let art = ui.add(
        detail,
        Icon::named("video-x-generic", m.icon_hero),
        Layout::default().align(Align::Center),
    );
    let title = ui.add(detail, Label::new("").wrap(true), Layout::default());
    role(ui, title, TextRole::Title);
    let meta = ui.add(detail, Label::new("").tone(Tone::Muted), Layout::default());
    let summary = ui.add(
        detail,
        Label::new("").wrap(true).max_lines(8),
        Layout::default(),
    );
    let actions = ui.add(
        detail,
        Container::new(),
        Layout::row().gap(Space::Sm).wrap(),
    );
    let play = ui.add(
        actions,
        Button::new("Play").style(ButtonStyle::Primary),
        Layout::default(),
    );
    let start_over = ui.add(actions, Button::new("Start over"), Layout::default());
    let open = ui.add(actions, Button::new("Open"), Layout::default());
    let watched = ui.add(actions, Button::new("Mark watched"), Layout::default());
    let (audio_row, audio) = pair(ui, detail.into(), "Audio");
    let (subs_row, subs) = pair(ui, detail.into(), "Subtitles");
    PlexIds {
        page,
        back,
        crumb,
        quality,
        home,
        resume_row,
        resume,
        added_row,
        added,
        grid,
        detail,
        art,
        title,
        meta,
        summary,
        play,
        start_over,
        open,
        watched,
        audio_row,
        audio,
        subs_row,
        subs,
    }
}

pub fn streams(item: &Metadata, kind: StreamKind) -> Vec<&Stream> {
    item.first_part()
        .map(|(_, p)| {
            p.streams
                .iter()
                .filter(|s| s.kind() == Some(kind))
                .collect()
        })
        .unwrap_or_default()
}

fn stream_label(s: &Stream) -> String {
    if !s.display_title.is_empty() {
        s.display_title.clone()
    } else if !s.language.is_empty() {
        s.language.clone()
    } else {
        s.codec.clone()
    }
}

pub fn resumable(item: &Metadata) -> bool {
    item.view_offset > RESUME_MIN_MS && item.view_offset + RESUME_MIN_MS < item.duration
}

pub const RESUME_MIN_MS: u64 = 30_000;

fn meta_line(item: &Metadata) -> String {
    let mut parts: Vec<String> = Vec::new();
    match item.kind {
        MediaKind::Episode => parts.push(format!(
            "{}  S{}E{}",
            item.grandparent_title,
            item.parent_index.unwrap_or(0),
            item.index.unwrap_or(0)
        )),
        MediaKind::Season => parts.push(item.parent_title.clone()),
        _ => {}
    }
    if let Some(y) = item.year {
        parts.push(y.to_string());
    }
    if item.duration > 0 {
        parts.push(rot_core::fmt::clock(item.duration as f64 / 1000.0));
    }
    if !item.content_rating.is_empty() {
        parts.push(item.content_rating.clone());
    }
    parts.retain(|p| !p.is_empty());
    parts.join("  ")
}

impl Media {
    pub(super) fn show_detail(&mut self, ui: &mut Ui, art: Option<Image>) {
        let ids = &self.ids.plex;
        let Some(p) = self.plex.picked.clone() else {
            ui.set_hidden(ids.detail, true);
            return;
        };
        ui.set_hidden(ids.detail, false);
        let item = p.full.as_ref().unwrap_or(&p.item);
        let playable = matches!(item.kind, MediaKind::Movie | MediaKind::Episode);
        let resume = playable && resumable(item);
        let (title, meta, summary) = (item.title.clone(), meta_line(item), item.summary.clone());
        let (watched_label, play_label) = (
            if item.watched() {
                "Mark unwatched"
            } else {
                "Mark watched"
            },
            if resume { "Resume" } else { "Play" },
        );
        ui.update(ids.title, |l| l.set_text(title));
        ui.update(ids.meta, |l| l.set_text(meta));
        ui.update(ids.summary, |l| l.set_text(summary));
        ui.update(ids.art, |i| match art {
            Some(img) => i.set_image(img),
            None => i.set_name("video-x-generic"),
        });
        ui.update(ids.play, |b| b.set_label(play_label));
        ui.update(ids.watched, |b| b.set_label(watched_label));
        ui.set_hidden(ids.play, !playable);
        ui.set_hidden(ids.start_over, !resume);
        ui.set_hidden(ids.open, playable);
        let audio = streams(item, StreamKind::Audio);
        let subs = streams(item, StreamKind::Subtitle);
        ui.set_hidden(ids.audio_row, !playable || audio.len() < 2);
        ui.set_hidden(ids.subs_row, !playable || subs.is_empty());
        let audio_items: Vec<String> = audio.iter().map(|s| stream_label(s)).collect();
        let audio_at = audio
            .iter()
            .position(|s| Some(s.id) == p.audio)
            .or_else(|| audio.iter().position(|s| s.selected));
        let sub_items: Vec<String> = std::iter::once("None".to_owned())
            .chain(subs.iter().map(|s| stream_label(s)))
            .collect();
        let sub_at = match p.subtitle {
            Some(NO_STREAM) => Some(0),
            Some(id) => subs.iter().position(|s| s.id == id).map(|i| i + 1),
            None => subs.iter().position(|s| s.selected).map(|i| i + 1),
        }
        .or(Some(0));
        ui.update(ids.audio, |c| {
            c.set_items(audio_items) | c.set_value(audio_at)
        });
        ui.update(ids.subs, |c| c.set_items(sub_items) | c.set_value(sub_at));
    }
}
