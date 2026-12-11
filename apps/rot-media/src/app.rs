use crate::cmd::Command;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use rot_desktop::Entry as AppEntry;
use rot_desktop::mime::MimeDb;
use rot_ui::StatusReport;
use rot_ui::standard::Configured;
use rot_ui::{
    Align, App, Column, Container, DialogId, Event, FileActions, Icon, Id, Label, Layout, List,
    ListRow, Menu, MenuBar, MenuItem, Message, NativeSurface, Separator, Slider, Space, SplitPane,
    StatusBar, Table, TextRole, Tone, Toolbar, Ui, VideoSurface, Waker, WidgetId,
};

mod commands;
mod plex;
mod plex_page;
mod refresh;

use rot_core::recent::Recent;

use crate::config::Config;
use crate::menus;
use crate::models::QueueModel;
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
    Plex,
}

const PAGES: [Page; 3] = [Page::Now, Page::Queue, Page::Plex];

struct HideControls(u64);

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
    transport: Id<Container>,
    video: Id<VideoSurface>,
    art: Id<Container>,
    title: Id<Label>,
    artist: Id<Label>,
    album: Id<Label>,
    queue: Id<Table<QueueModel>>,
    plex: plex_page::PlexIds,
    pages: [WidgetId; 3],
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
        let rows = vec![
            ListRow::new("Now playing").icon("media-playback-start"),
            ListRow::new("Queue").icon("view-list-symbolic"),
        ];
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
        ui.add(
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
                MenuItem::new("&Play", Command::QueuePlay),
                MenuItem::new("Move &up", Command::MoveUp),
                MenuItem::new("Move &down", Command::MoveDown),
                MenuItem::separator(),
                MenuItem::new("&Remove", Command::Remove),
            ])),
            Layout::default().grow(1.0),
        );
        let quality = rot_plex::VIDEO_QUALITIES
            .iter()
            .position(|q| q.id == cfg.plex.quality)
            .unwrap_or_default();
        let plex_ids = plex_page::build(ui, area.into(), quality);
        ui.add(root, Separator::horizontal(), Layout::default());
        let transport = ui.add(
            root,
            Container::new(),
            Layout::row()
                .wrap()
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
            Layout::default().width(m.search_w),
        );
        let right = ui.add(transport, Toolbar::new(Vec::new()), Layout::default());
        let status = ui.add(root, StatusBar::new(), Layout::default());
        let ids = Ids {
            bar,
            nav,
            transport,
            video,
            art,
            title,
            artist,
            album,
            queue,
            pages: [now.into(), queue_page.into(), plex_ids.page.into()],
            plex: plex_ids,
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
            inhibited: false,
            reselect: None,
            tags: Vec::new(),
            files: FileActions::new(SELF_IDS),
            db: MimeDb::load_system(),
            apps: None,
            plex: plex::Plex::new((m.icon_xl3 * 2.0).ceil() as u32),
        };
        app.hwdec = app.cfg.player.hwdec != "no";
        ui.set_hidden(app.ids.plex.detail, true);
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
        let _ = waker.spawn_job("apps", || AppsLoaded(Arc::new(rot_desktop::load_apps())));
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
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<crate::cmd::Command>().and::<rot_ui::FileAction>())
    }

    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.ids.bar,
            about: rot_ui::about!("Media", "org.rot.Media"),
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let problem = problem_line(&loaded.problems);
        let old = std::mem::replace(&mut self.cfg, loaded.value);
        self.bind_keys(ui);
        self.apply_player_config(ui, &old);
        self.sync_quality(ui);
        if let Some(p) = problem {
            self.problem(ui, p);
        }
    }
}
