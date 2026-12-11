use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use rot_desktop::Entry as AppEntry;
use rot_desktop::mime::MimeDb;
use rot_ui::StatusReport;
use rot_ui::standard::Configured;
use rot_ui::{
    Align, App, Column, Container, DialogId, Event, FileActions, Icon, IconGrid, Id, Label, Layout,
    List, ListRow, Menu, MenuBar, MenuItem, Message, NativeSurface, SearchField, Separator, Slider,
    SortDir, Space, SplitPane, StatusBar, Table, TextRole, Tone, Toolbar, Ui, VideoSurface, Waker,
    WidgetId,
};

mod commands;
mod library_ui;
mod plex;
mod refresh;

use rot_base::Lru;
use rot_core::recent::Recent;
use rot_ui::Image;

use crate::config::Config;
use crate::library::{self, Index, Song};
use crate::menus;
use crate::models::{GroupModel, QueueModel, SongsModel};
use crate::open;
use crate::video::Video;
use rot_core::config::{LayerTexts, Loaded};
use rot_playback::mpris::{self, Snapshot};
use rot_playback::player::{Lists, Player, Props};
use rot_ui::standard::{Component, problem_line};

const IDENTITY: mpris::Identity = mpris::Identity {
    bus_name: "rot_media",
    program: "rot-media",
    identity: "Rot Media",
    desktop_entry: "org.rot.Media",
    track_path: "/org/rot/media/track",
    rate_control: true,
    mime_types: &[
        "audio/mpeg",
        "audio/flac",
        "audio/ogg",
        "video/mp4",
        "video/x-matroska",
    ],
};
const SEEK_MAX: f64 = 10_000.0;
const SELF_IDS: &[&str] = &["org.rot.Media.desktop", "org.rot.Media"];
const URL_OK: u32 = 1;
const EQUALIZER: [(&str, &str); 5] = [
    ("brightness", "Brightness"),
    ("contrast", "Contrast"),
    ("saturation", "Saturation"),
    ("gamma", "Gamma"),
    ("hue", "Hue"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Now,
    Queue,
    Albums,
    Artists,
    Tracks,
    Genres,
}

const PAGES: [Page; 6] = [
    Page::Now,
    Page::Queue,
    Page::Albums,
    Page::Artists,
    Page::Tracks,
    Page::Genres,
];

const NAV: [(&str, &str, &str); 6] = [
    ("Now playing", "media-playback-start", "now"),
    ("Queue", "view-list", "queue"),
    ("Albums", "media-optical", "albums"),
    ("Artists", "avatar-default", "artists"),
    ("Tracks", "audio-x-generic", "tracks"),
    ("Genres", "folder-music", "genres"),
];

impl Page {
    fn index(self) -> usize {
        PAGES.iter().position(|p| *p == self).unwrap_or(0)
    }

    fn library(self) -> bool {
        !matches!(self, Page::Now | Page::Queue)
    }
}

struct HideControls(u64);

struct Cached(Index);

struct VideoFailed(String);

struct EqChanged {
    property: &'static str,
    value: f64,
}

struct Saved(Result<String, String>);

struct AppsLoaded(Arc<Vec<AppEntry>>);

type Sliders = Rc<RefCell<Vec<(&'static str, Id<Slider>)>>>;

enum Pending {
    Open,
    Folder,
    Url,
    Subtitle,
    SaveQueue,
    Equalizer(Sliders),
}

struct Ids {
    bar: Id<MenuBar>,
    nav: Id<List>,
    searchbar: Id<Container>,
    search: Id<SearchField>,
    transport: Id<Container>,
    video: Id<VideoSurface>,
    art: Id<Container>,
    cover: Id<Icon>,
    title: Id<Label>,
    artist: Id<Label>,
    album: Id<Label>,
    queue: Id<Table<QueueModel>>,
    albums: Id<IconGrid<GroupModel>>,
    artists: Id<Table<GroupModel>>,
    tracks: Id<Table<SongsModel>>,
    genres: Id<Table<GroupModel>>,
    pages: [WidgetId; 6],
    left: Id<Toolbar>,
    right: Id<Toolbar>,
    elapsed: Id<Label>,
    remaining: Id<Label>,
    seek: Id<Slider>,
    volume: Id<Slider>,
    status: Id<StatusBar>,
}

pub struct Media {
    cfg: Config,
    component: Component,
    preferences: Option<Option<String>>,
    ids: Ids,
    video: Option<Video>,
    player: Option<Player>,
    waker: Option<Waker>,
    shared: mpris::Shared,
    props: Props,
    lists: Lists,
    songs: Vec<Song>,
    cover_images: Rc<RefCell<Lru<u64, Image>>>,
    cover_paths: HashMap<u64, PathBuf>,
    recent: Recent,
    page: Page,
    fullscreen: bool,
    hide_gen: u64,
    dragging: bool,
    shuffle: bool,
    aspect: usize,
    deinterlace: bool,
    hwdec: bool,
    native: Option<NativeSurface>,
    size: Option<(u32, u32)>,
    startup: Vec<String>,
    members: [Vec<Vec<String>>; 3],
    sort: (usize, SortDir),
    filter: String,
    inhibited: bool,
    reselect: Option<u64>,
    tags: Vec<(DialogId, Pending)>,
    files: FileActions,
    db: MimeDb,
    apps: Option<Arc<Vec<AppEntry>>>,
    plex: plex::Plex,
}

fn role(ui: &mut Ui, id: impl Into<WidgetId>, text: TextRole) {
    ui.set_look(
        id,
        rot_ui::LookOverride {
            text: Some(text),
            ..rot_ui::LookOverride::default()
        },
    );
}

fn name_columns(first: &str) -> Vec<Column> {
    vec![
        Column::new(first).chars(36.0),
        Column::new("Tracks").chars(12.0),
        Column::new("Length").chars(10.0).numeric(true),
    ]
}

fn library_menu() -> Menu {
    Menu::new(vec![
        MenuItem::new("&Play", "lib.play"),
        MenuItem::new("Add to &queue", "lib.enqueue"),
    ])
}

fn tracks_table() -> Table<SongsModel> {
    Table::new(
        vec![
            Column::new("Title").chars(32.0).sortable(true),
            Column::new("Artist").chars(24.0).sortable(true),
            Column::new("Album").chars(24.0).sortable(true),
            Column::new("Genre").chars(14.0).sortable(true),
            Column::new("Length")
                .chars(8.0)
                .numeric(true)
                .sortable(true),
        ],
        SongsModel::default(),
    )
    .multi(true)
    .with_context_menu(library_menu())
}

fn group_table(first: &str) -> Table<GroupModel> {
    Table::new(name_columns(first), GroupModel::default())
        .multi(true)
        .with_context_menu(library_menu())
}

impl Media {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        startup: Vec<String>,
        preferences: Option<Option<String>>,
    ) -> Media {
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let m = ui.theme().metrics;
        let recent = Recent::load("media");
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let bar = ui.add(root, menus::bar(&recent), Layout::default());
        let body = ui.add(root, SplitPane::side(&m), Layout::default().grow(1.0));
        let rows = NAV
            .iter()
            .map(|(t, i, _)| ListRow::new(*t).icon(*i))
            .collect();
        let nav = ui.add(
            body,
            List::new(rows).activate_on_click(true),
            Layout::default(),
        );
        let stage = ui.add(
            body,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let searchbar = ui.add(
            stage,
            Container::with_background(),
            Layout::row().pad(Space::Sm).align(Align::Center),
        );
        let search = ui.add(
            searchbar,
            SearchField::new().placeholder("Search the library"),
            Layout::default().width(m.search_w),
        );
        let area = ui.add(stage, Container::new(), Layout::overlay().grow(1.0));
        let page_layout = || Layout::overlay().grow(1.0);
        let now = ui.add(area, Container::new(), page_layout());
        let video = ui.add(now, VideoSurface::new(), Layout::default());
        let art = ui.add(
            now,
            Container::with_background(),
            Layout::column()
                .align(Align::Center)
                .justify(rot_ui::Justify::Center)
                .gap(Space::Md),
        );
        let cover = ui.add(
            art,
            Icon::named("audio-x-generic", m.icon_hero),
            Layout::default(),
        );
        let title = ui.add(art, Label::new("Nothing playing"), Layout::default());
        role(ui, title, TextRole::Title);
        let artist = ui.add(art, Label::new("").tone(Tone::Muted), Layout::default());
        let album = ui.add(art, Label::new("").tone(Tone::Muted), Layout::default());
        let column = || Layout::column().align(Align::Stretch).grow(1.0);
        let queue_page = ui.add(area, Container::with_background(), column());
        let queue = ui.add(
            queue_page,
            Table::new(
                vec![
                    Column::new("").chars(3.0),
                    Column::new("Title").chars(40.0),
                    Column::new("Artist").chars(24.0),
                    Column::new("Length").chars(8.0).numeric(true),
                ],
                QueueModel::default(),
            )
            .multi(true)
            .with_context_menu(Menu::new(vec![
                MenuItem::new("&Play", "queue.play"),
                MenuItem::new("Move &up", "move_up"),
                MenuItem::new("Move &down", "move_down"),
                MenuItem::separator(),
                MenuItem::new("&Remove", "remove"),
            ])),
            Layout::default().grow(1.0),
        );
        let albums_page = ui.add(area, Container::with_background(), column());
        let albums = ui.add(
            albums_page,
            IconGrid::new(GroupModel {
                albums: true,
                ..GroupModel::default()
            })
            .icon_size(m.icon_xl3),
            Layout::default().grow(1.0),
        );
        let artists_page = ui.add(area, Container::with_background(), column());
        let artists = ui.add(
            artists_page,
            group_table("Artist"),
            Layout::default().grow(1.0),
        );
        let tracks_page = ui.add(area, Container::with_background(), column());
        let tracks = ui.add(tracks_page, tracks_table(), Layout::default().grow(1.0));
        let genres_page = ui.add(area, Container::with_background(), column());
        let genres = ui.add(
            genres_page,
            group_table("Genre"),
            Layout::default().grow(1.0),
        );
        ui.add(root, Separator::horizontal(), Layout::default());
        let transport = ui.add(
            root,
            Container::new(),
            Layout::row()
                .gap(Space::Sm)
                .pad(Space::Sm)
                .align(Align::Center),
        );
        let left = ui.add(transport, Toolbar::new(Vec::new()), Layout::default());
        let elapsed = ui.add(
            transport,
            Label::new("0:00"),
            Layout::default().min_w(m.value_w),
        );
        let seek = ui.add(
            transport,
            Slider::new(0.0, SEEK_MAX, 0.0).step(1.0).show_value(false),
            Layout::default().grow(1.0),
        );
        let remaining = ui.add(
            transport,
            Label::new("0:00"),
            Layout::default().min_w(m.value_w),
        );
        let volume = ui.add(
            transport,
            Slider::new(0.0, 150.0, f64::from(cfg.player.volume))
                .step(1.0)
                .show_value(false),
            Layout::default().width(m.form_control_w),
        );
        let right = ui.add(transport, Toolbar::new(Vec::new()), Layout::default());
        let status = ui.add(root, StatusBar::new(), Layout::default());
        let ids = Ids {
            bar,
            nav,
            searchbar,
            search,
            transport,
            video,
            art,
            cover,
            title,
            artist,
            album,
            queue,
            albums,
            artists,
            tracks,
            genres,
            pages: [
                now.into(),
                queue_page.into(),
                albums_page.into(),
                artists_page.into(),
                tracks_page.into(),
                genres_page.into(),
            ],
            left,
            right,
            elapsed,
            remaining,
            seek,
            volume,
            status,
        };
        ui.accept_drops(root, &["text/uri-list"]);
        let mut app = Media {
            cfg,
            component,
            preferences,
            ids,
            video: None,
            player: None,
            waker: None,
            shared: Arc::new(Mutex::new(Snapshot::default())),
            props: Props {
                speed: 1.0,
                idle: true,
                sub_visible: true,
                ..Props::default()
            },
            lists: Lists::default(),
            songs: Vec::new(),
            cover_images: Rc::new(RefCell::new(Lru::new(0))),
            cover_paths: HashMap::new(),
            recent,
            page: Page::Now,
            fullscreen: false,
            hide_gen: 0,
            dragging: false,
            shuffle: false,
            aspect: 0,
            deinterlace: false,
            hwdec: true,
            native: None,
            size: None,
            startup,
            members: [Vec::new(), Vec::new(), Vec::new()],
            sort: (0, SortDir::Asc),
            filter: String::new(),
            inhibited: false,
            reselect: None,
            tags: Vec::new(),
            files: FileActions::new(SELF_IDS),
            db: MimeDb::load_system(),
            apps: None,
            plex: plex::Plex::default(),
        };
        app.hwdec = app.cfg.player.hwdec != "no";
        app.bind_keys(ui);
        if let Some(p) = problem {
            app.problem(ui, p);
        }
        app.show_page(ui, Page::Now);
        app.transport(ui);
        app
    }
}

impl App for Media {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        match self
            .cfg
            .player_options()
            .and_then(|o| Player::new(&o, waker.clone()))
        {
            Ok((p, warnings)) => {
                self.player = Some(p);
                for w in warnings {
                    self.problem(ui, w);
                }
            }
            Err(e) => self.problem(ui, e),
        }
        if let Err(e) = mpris::spawn(IDENTITY, waker.clone(), self.shared.clone()) {
            self.problem(ui, format!("Cannot start the media key service: {e}"));
        }
        self.waker = Some(waker.clone());
        self.plex_start(ui, &waker);
        let folders = self.cfg.library_folders();
        let _ = waker.spawn_job("apps", || AppsLoaded(Arc::new(rot_desktop::load_apps())));
        let _ = waker.spawn_job("library-cache", || Cached(library::load_cached()));
        let _ = waker.spawn_job("library-scan", move || library::scan(&folders));
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
        let startup = std::mem::take(&mut self.startup);
        if !startup.is_empty() {
            self.open_items(ui, open::expand(&startup), true);
        }
        let volume = f64::from(self.cfg.player.volume);
        ui.update(self.ids.volume, |s| s.set_value(volume));
    }

    fn key(&mut self, ui: &mut Ui, _k: &rot_ui::KeyPress) -> bool {
        self.reveal(ui);
        false
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        self.deliver(ui, msg);
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        self.handle(ui, e);
    }
}

impl rot_ui::standard::Configured for Media {
    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.ids.bar,
            about: rot_ui::about!("Media", "multimedia-player"),
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let problem = problem_line(&loaded.problems);
        let old = std::mem::replace(&mut self.cfg, loaded.value);
        self.bind_keys(ui);
        self.apply_player_config(ui, &old);
        if let Some(p) = problem {
            self.problem(ui, p);
        }
    }
}
