use rot_ui::StatusReport as _;
use rot_ui::standard::Configured as _;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use rot_base::Lru;
use rot_core::config::Loaded;
use rot_playback::mpris::{self, Snapshot};
use rot_playback::player::{Lists, Player, Props};
use rot_plex::{Client, Session};
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    Align, App, Column, ColumnWidth, Container, Event, Icon, IconGrid, Id, Image, Label, Layout, List, MenuBar,
    Message, SearchField, Separator, Slider, Space, SplitPane, StatusBar, Table, TextRole, Toolbar,
    Ui, Waker, WidgetId,
};

mod browse;
mod dialogs;
mod events;
mod palette;
mod play;
mod plex;

use crate::config::Config;
use crate::field::{FIELDS, Field};
use crate::library::Shared;
use crate::menus;
use crate::models::{AlbumModel, FacetModel, QueueItem, QueueModel, TrackModel};
use crate::playlist::Smart;
use crate::query::Expr;
use crate::source::{LocalSource, Source};
use crate::view::{Facet, Sort};

pub const SEEK_MAX: f64 = 10_000.0;
pub const FACET_SLOTS: usize = 4;
pub const FILL_LIMIT: usize = 2000;
pub const COVER_CACHE_BYTES: usize = 16 << 20;
pub const RECENT_LIMIT: usize = 200;
pub const HIGH_RATING: &str = "rating:>=4";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Library,
    Queue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Replace,
    Append,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    Recent,
    HighlyRated,
    NeverPlayed,
    MissingArt,
    MissingTags,
    Duplicates,
}

pub const BUILTINS: [(Builtin, &str, &str); 6] = [
    (Builtin::Recent, "Recently added", "document-open-recent"),
    (Builtin::HighlyRated, "Highly rated", "emblem-favorite"),
    (Builtin::NeverPlayed, "Never played", "media-playback-start"),
    (Builtin::MissingArt, "Missing artwork", "image-missing"),
    (Builtin::MissingTags, "Missing tags", "dialog-warning"),
    (Builtin::Duplicates, "Duplicates", "edit-copy"),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Library(usize),
    Queue,
    Builtin(Builtin),
    Saved(String),
    Smart(usize),
    PlexPlaylist {
        corpus: usize,
        key: rot_plex::RatingKey,
        title: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    All,
    Expr(Expr),
    Ids(Vec<u32>),
    Duplicates,
}

#[derive(Clone, Debug)]
pub struct Browse {
    pub corpus: usize,
    pub scope: Scope,
    pub sort: Sort,
    pub limit: Option<usize>,
    pub text: String,
    pub query: Expr,
    pub facets: Vec<Facet>,
    pub generation: u64,
}

pub struct PlexInfo {
    pub machine: String,
    pub library: rot_plex::Library,
    pub session: Session,
}

pub struct Corpus {
    pub name: String,
    pub source: Box<dyn Source>,
    pub lib: Shared,
    pub ranks: Arc<Vec<u32>>,
    pub plex: Option<PlexInfo>,
}

impl Corpus {
    pub fn suggestions(&self, f: Field) -> Vec<String> {
        let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for t in self.lib.tracks() {
            let text = f.text(&t);
            seen.extend(
                text.split("; ")
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned),
            );
            if seen.len() >= SUGGESTION_LIMIT {
                break;
            }
        }
        seen.into_iter().collect()
    }
}

const ARTWORK_KEPT: usize = 256;
const SUGGESTION_LIMIT: usize = 5000;

pub type FacetSlot = (Id<Label>, Id<Table<FacetModel>>, Id<Container>);

pub struct Ids {
    pub bar: Id<MenuBar>,
    pub body: Id<SplitPane>,
    pub nav: Id<List>,
    pub searchbar: Id<Container>,
    pub search: Id<SearchField>,
    pub facets_row: Id<Container>,
    pub facets: Vec<FacetSlot>,
    pub library_page: Id<Container>,
    pub queue_page: Id<Container>,
    pub tracks: Id<Table<TrackModel>>,
    pub artwork: Id<IconGrid<AlbumModel>>,
    pub queue: Id<Table<QueueModel>>,
    pub cover: Id<Icon>,
    pub title: Id<Label>,
    pub artist: Id<Label>,
    pub left: Id<Toolbar>,
    pub right: Id<Toolbar>,
    pub elapsed: Id<Label>,
    pub remaining: Id<Label>,
    pub seek: Id<Slider>,
    pub volume: Id<Slider>,
    pub status: Id<StatusBar>,
}

pub enum Pending {
    OpenFiles,
    OpenFolder,
    SaveQueue,
    SaveSmart,
    ExportM3u,
    ExportCsv,
    ExportJson,
    TagPlan {
        corpus: usize,
        plan: Vec<(u32, Vec<(Field, String)>)>,
    },
    EditTags {
        ids: Vec<u32>,
        corpus: usize,
        initial: Vec<(Field, String)>,
    },
    RenameForm {
        ids: Vec<u32>,
        corpus: usize,
    },
    RenamePlan(crate::collect::rename::Plan),
    PlexSignIn,
    Palette(Vec<crate::cmd::Command>),
    Jump(Vec<String>),
    Device(Vec<rot_playback::player::AudioDevice>),
}

pub struct Music {
    pub cfg: Config,
    pub component: Component,
    pub ids: Ids,
    pub waker: Option<Waker>,
    pub player: Option<Player>,
    pub shared: mpris::Shared,
    pub props: Props,
    pub lists: Lists,
    pub corpora: Vec<Corpus>,
    pub entries: Vec<Entry>,
    pub smart: Vec<Smart>,
    pub saved: Vec<String>,
    pub plex_playlists: Vec<(usize, rot_plex::Metadata)>,
    pub targets: Vec<Entry>,
    pub entry: usize,
    pub page: Page,
    pub browse: Browse,
    pub columns: Vec<Field>,
    pub queue: Vec<QueueItem>,
    pub shuffle: bool,
    pub dragging: bool,
    pub covers: Rc<RefCell<Lru<u64, Image>>>,
    pub thumbs: Rc<rot_ui::Thumbs>,
    pub art_sessions: crate::art::Sessions,
    pub cover_files: HashMap<u64, std::path::PathBuf>,
    pub counted: Option<usize>,
    pub timeline_generation: u64,
    pub session_id: String,
    pub user: crate::library::user::UserData,
    pub user_gen: u64,
    pub startup: Vec<String>,
    pub preferences: Option<Option<String>>,
    pub client: Option<Client>,
    pub account: Option<Secret>,
    pub signin: rot_plex::signin::SignIn,
    pub cancel: CancelToken,
    pub watch: Option<rot_core::watch::Guard>,
    pub mini: bool,
    pub scanning: bool,
    pub rescan_due: bool,
    pub quality_index: usize,
    pub cover_px: u32,
    pub tags_dialogs: Vec<(rot_ui::DialogId, Pending)>,
}

pub fn role(ui: &mut Ui, id: impl Into<WidgetId>, text: TextRole) {
    ui.set_look(
        id,
        rot_ui::LookOverride {
            text: Some(text),
            ..rot_ui::LookOverride::default()
        },
    );
}

fn track_table(columns: &[Field], model: TrackModel) -> Table<TrackModel> {
    let cols = FIELDS
        .iter()
        .map(|i| {
            let width = if i.kind.numeric() {
                ColumnWidth::Auto
            } else {
                ColumnWidth::Chars(i.chars)
            };
            Column::new(i.title)
                .width(width)
                .numeric(i.kind.numeric())
                .sortable(true)
                .visible(columns.contains(&i.field))
        })
        .collect();
    Table::new(cols, model)
        .multi(true)
        .drag_source(true)
        .with_context_menu(menus::track_menu())
}

fn queue_table() -> Table<QueueModel> {
    Table::new(
        vec![
            Column::new("").chars(3.0),
            Column::new("Title").chars(40.0),
            Column::new("Artist").chars(24.0),
            Column::new("Album").chars(24.0),
            Column::new("Length").chars(8.0).numeric(true),
        ],
        QueueModel::default(),
    )
    .multi(true)
    .with_context_menu(menus::queue_menu())
}

impl Music {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        startup: Vec<String>,
        preferences: Option<Option<String>>,
    ) -> Music {
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let m = ui.theme().metrics;
        let columns = cfg.columns();
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let quality_index = rot_plex::AUDIO_QUALITIES
            .iter()
            .position(|(q, _)| *q == cfg.quality())
            .unwrap_or(0);
        let bar = ui.add(
            root,
            menus::bar(
                &columns,
                quality_index,
                cfg.view.facets_shown,
                cfg.view.artwork,
                cfg.view.sidebar_shown,
                false,
            ),
            Layout::default(),
        );
        let body = ui.add(root, SplitPane::side(&m), Layout::default().grow(1.0));
        let nav = ui.add(
            body,
            List::new(Vec::new()).activate_on_click(true),
            Layout::default(),
        );
        let main = ui.add(
            body,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let searchbar = ui.add(
            main,
            Container::with_background(),
            Layout::row()
                .pad(Space::Sm)
                .gap(Space::Sm)
                .align(Align::Center),
        );
        let search = ui.add(
            searchbar,
            SearchField::new()
                .placeholder("Search, or query: artist:miles year:>1990 rating:>=4 format:flac"),
            Layout::default().grow(1.0),
        );
        let facets_row = ui.add(
            main,
            Container::with_background(),
            Layout::row()
                .pad(Space::Sm)
                .gap(Space::Sm)
                .align(Align::Stretch),
        );
        let facet_fields = cfg.facets();
        let mut facets = Vec::new();
        for slot in 0..FACET_SLOTS {
            let col = ui.add(
                facets_row,
                Container::new(),
                Layout::column().align(Align::Stretch).grow(1.0),
            );
            let title = facet_fields.get(slot).map_or("", |f| f.info().title);
            let label = ui.add(
                col,
                Label::new(title).tone(rot_ui::Tone::Muted),
                Layout::default(),
            );
            let all = facet_fields.get(slot).map_or("All", |f| f.info().title);
            let table = ui.add(
                col,
                Table::new(
                    vec![
                        Column::new("Name").width(ColumnWidth::Fr(1.0)),
                        Column::new("Tracks")
                            .width(ColumnWidth::Auto)
                            .numeric(true),
                    ],
                    FacetModel::new(format!("All {all}")),
                )
                .multi(true)
                .visible_rows(7),
                Layout::default().grow(1.0),
            );
            if slot >= facet_fields.len() {
                ui.set_hidden(col, true);
            }
            facets.push((label, table, col));
        }
        let pages = ui.add(main, Container::new(), Layout::overlay().grow(1.0));
        let page = || Layout::column().align(Align::Stretch).grow(1.0);
        let library_page = ui.add(pages, Container::with_background(), page());
        let tracks = ui.add(
            library_page,
            track_table(
                &columns,
                TrackModel::new(Arc::new(crate::library::Library::default())),
            ),
            Layout::default().grow(1.0),
        );
        let artwork = ui.add(
            library_page,
            IconGrid::new(AlbumModel::default()).icon_size(m.icon_xl3),
            Layout::default().grow(1.0),
        );
        ui.set_hidden(artwork, true);
        let queue_page = ui.add(pages, Container::with_background(), page());
        let queue = ui.add(queue_page, queue_table(), Layout::default().grow(1.0));
        ui.add(root, Separator::horizontal(), Layout::default());
        let transport = ui.add(
            root,
            Container::new(),
            Layout::row()
                .gap(Space::Sm)
                .pad(Space::Sm)
                .align(Align::Center),
        );
        let cover = ui.add(
            transport,
            Icon::named("audio-x-generic", m.icon_xl2),
            Layout::default(),
        );
        let info = ui.add(
            transport,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .width(m.search_w)
                .shrink(0.0),
        );
        let title = ui.add(info, Label::new("Nothing playing"), Layout::default());
        role(ui, title, TextRole::Title);
        let artist = ui.add(
            info,
            Label::new("").tone(rot_ui::Tone::Muted),
            Layout::default(),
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
            Slider::new(0.0, 150.0, f64::from(cfg.playback.volume))
                .step(1.0)
                .show_value(false),
            Layout::default().width(m.search_w),
        );
        let right = ui.add(transport, Toolbar::new(Vec::new()), Layout::default());
        let status = ui.add(root, StatusBar::new(), Layout::default());
        ui.accept_drops(root, &["text/uri-list"]);
        let ids = Ids {
            bar,
            body,
            nav,
            searchbar,
            search,
            facets_row,
            facets,
            library_page,
            queue_page,
            tracks,
            artwork,
            queue,
            cover,
            title,
            artist,
            left,
            right,
            elapsed,
            remaining,
            seek,
            volume,
            status,
        };
        let sort = Sort {
            field: cfg.sort_field(),
            descending: cfg.view.sort_descending,
        };
        let facet_state = facet_fields
            .iter()
            .map(|f| Facet {
                field: *f,
                chosen: Default::default(),
            })
            .collect();
        let art_sessions: crate::art::Sessions = Arc::default();
        let thumbs = {
            let held = art_sessions.clone();
            let edge = rot_base::px(m.icon_xl3 * 2.0, 1.0) as u32;
            Rc::new(rot_ui::Thumbs::bounded(ARTWORK_KEPT, move |p| {
                crate::art::thumb(&held, edge, p)
            }))
        };
        let mut app = Music {
            component,
            ids,
            waker: None,
            player: None,
            shared: Arc::new(Mutex::new(Snapshot::default())),
            props: Props {
                speed: 1.0,
                idle: true,
                ..Props::default()
            },
            lists: Lists::default(),
            corpora: vec![Corpus {
                name: "Library".to_owned(),
                source: Box::new(LocalSource),
                lib: Arc::new(crate::library::Library::default()),
                ranks: Arc::new(Vec::new()),
                plex: None,
            }],
            entries: Vec::new(),
            smart: crate::playlist::smart_list(),
            saved: crate::playlist::saved(),
            plex_playlists: Vec::new(),
            targets: Vec::new(),
            entry: 0,
            page: Page::Library,
            browse: Browse {
                corpus: 0,
                scope: Scope::All,
                sort,
                limit: None,
                text: String::new(),
                query: Expr::All,
                facets: facet_state,
                generation: 0,
            },
            columns,
            queue: Vec::new(),
            shuffle: false,
            dragging: false,
            covers: Rc::new(RefCell::new(Lru::new(COVER_CACHE_BYTES))),
            thumbs,
            art_sessions,
            cover_files: HashMap::new(),
            counted: None,
            timeline_generation: 0,
            session_id: crate::app::play::session_token(),
            user: crate::library::user::UserData::default(),
            user_gen: 0,
            startup,
            preferences,
            client: None,
            account: None,
            signin: rot_plex::signin::SignIn::default(),
            cancel: CancelToken::new(),
            watch: None,
            mini: false,
            scanning: false,
            rescan_due: false,
            quality_index,
            cover_px: rot_base::px(m.icon_xl2, 1.0) as u32,
            tags_dialogs: Vec::new(),
            cfg,
        };
        app.apply_chrome(ui);
        app.bind_keys(ui);
        if let Some(p) = problem {
            app.problem(ui, p);
        }
        app.rebuild_nav(ui);
        app.show_page(ui, Page::Library);
        app.transport(ui);
        app
    }
}

impl rot_ui::StatusReport for Music {
    fn status_bar(&self) -> Id<StatusBar> {
        self.ids.status
    }
}

impl rot_ui::standard::Configured for Music {
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<crate::cmd::Command>())
    }

    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.ids.bar,
            about: rot_ui::about!("Music", "org.rot.Music"),
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        self.reload_config(ui, texts);
    }
}

impl App for Music {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.waker = Some(waker.clone());
        self.thumbs.set_waker(waker.clone());
        self.start_player(ui, &waker);
        self.start_library(ui, &waker);
        self.start_plex(ui, &waker);
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
        let startup = std::mem::take(&mut self.startup);
        if !startup.is_empty() {
            self.open_paths(ui, &startup, Place::Replace);
        }
        let v = f64::from(self.cfg.playback.volume);
        ui.update(self.ids.volume, |s| s.set_value(v));
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        self.deliver(ui, msg);
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: rot_core::config::LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        self.handle(ui, e);
    }
}
