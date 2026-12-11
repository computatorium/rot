use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rot_playback::player::Add;
use rot_plex::signin::{self, Offered, PollDue, Polled, Step};
use rot_plex::{
    Choice, Client, DownloadCache, Library, LibraryKind, MediaKind, Metadata, Page, PlayState,
    RatingKey, Server, Session, Sort, StreamKind, Timeline, discovery, store, video_quality,
};
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;
use rot_ui::{
    DeviceCode, DialogId, DialogResult, Empty, Event, Image, ListRow, StatusReport, Ui, Waker,
    WidgetId,
};

use super::plex_page::{NO_STREAM, resumable, streams};
use super::{Media, Page as View};

const PRODUCT: &str = "Rot Media";
const TICK_EVERY: Duration = Duration::from_secs(10);
const PAGES: u32 = 40;
const SERVER_LIMIT: usize = 16;
const HUB_LIMIT: usize = 60;
const WATCHED_AT: f64 = 0.9;
const POSTERS_KEPT: usize = 256;
const POSTER_CACHE: u64 = 256 << 20;

type Sessions = Arc<Mutex<Vec<Session>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Library,
    Resume,
    Added,
}

#[derive(Clone)]
enum Nav {
    Now,
    Queue,
    SignIn,
    Home(String),
    Library(String, Library),
}

#[derive(Clone)]
enum Source {
    Home(String),
    Library(String, Library),
    Children(String, Box<Metadata>),
}

#[derive(Clone)]
struct Crumb {
    title: String,
    source: Source,
}

#[derive(Clone)]
pub struct Picked {
    pub item: Metadata,
    pub machine: String,
    pub full: Option<Metadata>,
    pub audio: Option<u64>,
    pub subtitle: Option<u64>,
    art: Option<Image>,
}

struct Link {
    session: Session,
    libraries: Vec<Library>,
}

struct Now {
    session: Session,
    key: RatingKey,
    duration_ms: u64,
    scrobbled: bool,
}

pub struct Plex {
    client: Option<Client>,
    account: Option<Secret>,
    links: Vec<Link>,
    sessions: Sessions,
    thumbs: Rc<rot_ui::Thumbs>,
    signin: signin::SignIn,
    signin_dialog: Option<DialogId>,
    nav: Vec<Nav>,
    stack: Vec<Crumb>,
    token: u64,
    detail_token: u64,
    pub picked: Option<Picked>,
    now: Option<Now>,
    tick: u64,
    cancel: CancelToken,
    session_id: String,
}

struct Token(Result<Option<Secret>, String>);
struct Servers(Result<Vec<Server>, String>);
struct Linked(Result<Link, String>);
struct Chunk {
    token: u64,
    slot: Slot,
    items: Result<Vec<Metadata>, String>,
    last: bool,
}
struct Detailed(u64, Result<Option<Metadata>, String>);
struct Playing(Result<Start, String>);
struct Tick(u64);
struct Quiet(Result<(), String>);
struct Marked(RatingKey, Result<bool, String>);

struct Start {
    session: Session,
    item: Metadata,
    plan: rot_plex::Plan,
    options: Vec<(&'static str, String)>,
}

fn art_cache() -> Option<DownloadCache> {
    DownloadCache::artwork(POSTER_CACHE).ok()
}

fn fetch_poster(sessions: &Sessions, edge: u32, path: &Path) -> Option<Image> {
    let text = path.to_str()?;
    let (machine, art) = text.split_once('/')?;
    let art = format!("/{art}");
    let session = sessions
        .lock()
        .ok()?
        .iter()
        .find(|s| s.machine_id() == machine)
        .cloned()?;
    let cache = art_cache()?;
    let mut hasher = DefaultHasher::new();
    art.hash(&mut hasher);
    let name = hasher.finish().to_string();
    let dest = match cache.lookup(machine, &name, "img") {
        Some(p) => p,
        None => {
            let dest = cache.path_for(machine, &name, "img");
            session.fetch_artwork(&art, edge, &dest).ok()?;
            dest
        }
    };
    let frame = rot_codec::thumbnail(&dest, edge).ok()?;
    Image::from_rgba(frame.w, frame.h, frame.rgba).ok()
}

fn pages(
    reply: &Waker,
    token: u64,
    slot: Slot,
    mut next: impl FnMut(u32) -> rot_plex::Result<Page>,
) -> Chunk {
    let mut start = 0;
    for _ in 0..PAGES {
        match next(start) {
            Err(e) => {
                return Chunk {
                    token,
                    slot,
                    items: Err(e.to_string()),
                    last: true,
                };
            }
            Ok(page) => {
                let n = u32::try_from(page.items.len()).unwrap_or(u32::MAX);
                let done = page.complete() || n == 0;
                start += n;
                if done {
                    return Chunk {
                        token,
                        slot,
                        items: Ok(page.items),
                        last: true,
                    };
                }
                reply.send(Chunk {
                    token,
                    slot,
                    items: Ok(page.items),
                    last: false,
                });
            }
        }
    }
    Chunk {
        token,
        slot,
        items: Ok(Vec::new()),
        last: true,
    }
}

fn video_kind(l: &Library) -> MediaKind {
    if l.kind == LibraryKind::Show {
        MediaKind::Show
    } else {
        MediaKind::Movie
    }
}

fn ordinal(item: &Metadata, kind: StreamKind, id: u64) -> Option<usize> {
    streams(item, kind)
        .iter()
        .position(|s| s.id == id)
        .map(|i| i + 1)
}

impl Plex {
    pub fn new(edge: u32) -> Plex {
        let sessions: Sessions = Arc::default();
        let held = sessions.clone();
        Plex {
            client: None,
            account: None,
            links: Vec::new(),
            thumbs: Rc::new(rot_ui::Thumbs::bounded(POSTERS_KEPT, move |p| {
                fetch_poster(&held, edge, p)
            })),
            sessions,
            signin: signin::SignIn::default(),
            signin_dialog: None,
            nav: Vec::new(),
            stack: Vec::new(),
            token: 0,
            detail_token: 0,
            picked: None,
            now: None,
            tick: 0,
            cancel: CancelToken::default(),
            session_id: String::new(),
        }
    }

    fn entries(&self) -> Vec<Nav> {
        let mut v = vec![Nav::Now, Nav::Queue];
        if self.account.is_none() {
            v.push(Nav::SignIn);
        }
        for l in &self.links {
            let machine = l.session.machine_id().to_owned();
            v.push(Nav::Home(machine.clone()));
            v.extend(
                l.libraries
                    .iter()
                    .map(|lib| Nav::Library(machine.clone(), lib.clone())),
            );
        }
        v
    }

    fn link(&self, machine: &str) -> Option<&Link> {
        self.links
            .iter()
            .find(|l| l.session.machine_id() == machine)
    }

    fn label(&self, n: &Nav) -> ListRow {
        match n {
            Nav::Now => ListRow::new("Now playing").icon("media-playback-start"),
            Nav::Queue => ListRow::new("Queue").icon("view-list-symbolic"),
            Nav::SignIn => ListRow::new("Sign in to Plex").icon("network-server"),
            Nav::Home(m) => ListRow::new(self.link(m).map_or("Plex", |l| l.session.name()))
                .icon("network-server"),
            Nav::Library(_, lib) => ListRow::new(lib.title.clone())
                .icon("folder-videos")
                .detail(""),
        }
    }
}

impl Media {
    pub(super) fn plex_detach(&mut self) {
        self.plex.now = None;
    }

    pub(super) fn plex_start(&mut self, ui: &mut Ui, waker: &Waker) {
        match Client::load(PRODUCT) {
            Ok(c) => self.plex.client = Some(c),
            Err(e) => return self.problem(ui, format!("Plex is unavailable: {e}")),
        }
        self.plex.thumbs.set_waker(waker.clone());
        self.plex.session_id = format!("rot-media-{}-{}", std::process::id(), rot_core::fmt::now());
        self.rebuild_nav(ui);
        let _ = waker.spawn_job("plex-token", || {
            Token(store::load_token().map_err(|e| e.to_string()))
        });
        let _ = waker.spawn_job("plex-art-prune", || {
            if let Some(c) = art_cache() {
                c.evict(&[]);
            }
            Quiet(Ok(()))
        });
    }

    pub(super) fn rebuild_nav(&mut self, ui: &mut Ui) {
        let entries = self.plex.entries();
        let rows: Vec<ListRow> = entries.iter().map(|n| self.plex.label(n)).collect();
        let selected = match self.page {
            View::Now => Some(0),
            View::Queue => Some(1),
            View::Plex => self.plex.stack.first().and_then(|c| {
                entries.iter().position(|n| match (n, &c.source) {
                    (Nav::Home(a), Source::Home(b)) => a == b,
                    (Nav::Library(a, l), Source::Library(b, k)) => a == b && l.key == k.key,
                    _ => false,
                })
            }),
        };
        self.plex.nav = entries;
        ui.update(self.ids.nav, |l| {
            l.set_rows(rows);
            l.set_value(selected)
        });
    }

    pub(super) fn select_nav(&mut self, ui: &mut Ui, index: usize) {
        let Some(nav) = self.plex.nav.get(index).cloned() else {
            return;
        };
        match nav {
            Nav::Now => self.show_page(ui, View::Now),
            Nav::Queue => self.show_page(ui, View::Queue),
            Nav::SignIn => self.plex_sign_in(ui),
            Nav::Home(m) => {
                let title = self.plex.link(&m).map_or("Plex", |l| l.session.name());
                let crumb = Crumb {
                    title: title.to_owned(),
                    source: Source::Home(m),
                };
                self.open_source(ui, crumb, false);
            }
            Nav::Library(m, lib) => {
                let crumb = Crumb {
                    title: lib.title.clone(),
                    source: Source::Library(m, lib),
                };
                self.open_source(ui, crumb, false);
            }
        }
    }

    fn reset_grid(&mut self, ui: &mut Ui, slot: Slot, machine: &str) {
        let id = self.slot_id(slot);
        let thumbs = Some(self.plex.thumbs.clone());
        let machine = machine.to_owned();
        ui.update(id, |g| {
            g.update(|m| {
                m.items.clear();
                m.machine = machine;
                m.thumbs = thumbs;
            })
        });
        let loading = Some(Empty::new("Loading…"));
        ui.update(id, |g| g.set_empty(loading));
    }

    fn slot_id(&self, slot: Slot) -> rot_ui::Id<rot_ui::IconGrid<crate::models::PosterModel>> {
        match slot {
            Slot::Library => self.ids.plex.grid,
            Slot::Resume => self.ids.plex.resume,
            Slot::Added => self.ids.plex.added,
        }
    }

    fn open_source(&mut self, ui: &mut Ui, crumb: Crumb, push: bool) {
        let (Some(w), true) = (self.waker.clone(), self.plex.client.is_some()) else {
            return;
        };
        self.plex.token += 1;
        let token = self.plex.token;
        if push {
            self.plex.stack.push(crumb.clone());
        } else {
            self.plex.stack = vec![crumb.clone()];
        }
        self.plex.picked = None;
        self.show_detail(ui, None);
        self.show_page(ui, View::Plex);
        let trail = self
            .plex
            .stack
            .iter()
            .map(|c| c.title.as_str())
            .collect::<Vec<_>>()
            .join(" / ");
        ui.update(self.ids.plex.crumb, |l| l.set_text(trail));
        ui.set_disabled(self.ids.plex.back, self.plex.stack.len() < 2);
        let home = matches!(crumb.source, Source::Home(_));
        ui.set_hidden(self.ids.plex.home, !home);
        ui.set_hidden(self.ids.plex.grid, home);
        match crumb.source {
            Source::Home(machine) => {
                let Some(session) = self.plex.link(&machine).map(|l| l.session.clone()) else {
                    return;
                };
                let libraries: Vec<Library> = self
                    .plex
                    .link(&machine)
                    .map(|l| l.libraries.clone())
                    .unwrap_or_default();
                for slot in [Slot::Resume, Slot::Added] {
                    self.reset_grid(ui, slot, &machine);
                }
                ui.set_hidden(self.ids.plex.resume_row, false);
                ui.set_hidden(self.ids.plex.added_row, false);
                let (s, reply) = (session.clone(), w.clone());
                let _ = w.spawn_job("plex-resume", move || Chunk {
                    token,
                    slot: Slot::Resume,
                    items: s
                        .continue_watching()
                        .map(|mut v| {
                            v.truncate(HUB_LIMIT);
                            v
                        })
                        .map_err(|e| e.to_string()),
                    last: true,
                });
                let _ = reply;
                let _ = w.spawn_job("plex-added", move || {
                    let mut all: Vec<Metadata> = Vec::new();
                    for lib in &libraries {
                        match session.recently_added(lib, video_kind(lib)) {
                            Ok(v) => all.extend(v),
                            Err(e) => {
                                return Chunk {
                                    token,
                                    slot: Slot::Added,
                                    items: Err(e.to_string()),
                                    last: true,
                                };
                            }
                        }
                    }
                    all.sort_by_key(|m| std::cmp::Reverse(m.added_at));
                    all.truncate(HUB_LIMIT);
                    Chunk {
                        token,
                        slot: Slot::Added,
                        items: Ok(all),
                        last: true,
                    }
                });
            }
            Source::Library(machine, lib) => {
                let Some(session) = self.plex.link(&machine).map(|l| l.session.clone()) else {
                    return;
                };
                self.reset_grid(ui, Slot::Library, &machine);
                let reply = w.clone();
                let _ = w.spawn_job("plex-load", move || {
                    pages(&reply, token, Slot::Library, |start| {
                        session.items(&lib, video_kind(&lib), Sort::Title, start)
                    })
                });
            }
            Source::Children(machine, item) => {
                let Some(session) = self.plex.link(&machine).map(|l| l.session.clone()) else {
                    return;
                };
                self.reset_grid(ui, Slot::Library, &machine);
                let reply = w.clone();
                let _ = w.spawn_job("plex-load", move || {
                    pages(&reply, token, Slot::Library, |start| {
                        session.children(&item.rating_key, start)
                    })
                });
            }
        }
    }

    fn on_chunk(&mut self, ui: &mut Ui, c: Chunk) {
        if c.token != self.plex.token {
            return;
        }
        let id = self.slot_id(c.slot);
        match c.items {
            Ok(items) => {
                let more = !items.is_empty();
                ui.update(id, |g| {
                    g.update(|m| {
                        m.items
                            .extend(items.into_iter().filter(|i| i.kind != MediaKind::Other))
                    })
                });
                if more || c.last {
                    let empty = ui.get(id).is_some_and(|g| g.model().items.is_empty());
                    if c.last && empty {
                        if c.slot == Slot::Library {
                            let e = Some(Empty::new("Nothing here"));
                            ui.update(id, |g| g.set_empty(e));
                        } else {
                            let row = if c.slot == Slot::Resume {
                                self.ids.plex.resume_row
                            } else {
                                self.ids.plex.added_row
                            };
                            ui.set_hidden(row, true);
                        }
                    } else if !empty {
                        ui.update(id, |g| g.set_empty(None));
                    }
                }
            }
            Err(e) => {
                let hint = Some(Empty::new("Could not load").hint(e.clone()));
                ui.update(id, |g| g.set_empty(hint));
                self.problem(ui, format!("Plex: {e}"));
            }
        }
    }

    fn pick(&self, ui: &Ui, w: WidgetId, key: u64) -> Option<(Metadata, String, Option<Image>)> {
        let row = usize::try_from(key).ok()?;
        let slot = [Slot::Library, Slot::Resume, Slot::Added]
            .into_iter()
            .find(|s| self.slot_id(*s).id() == w)?;
        let grid = ui.get(self.slot_id(slot))?;
        let item = grid.model().items.get(row)?.clone();
        let art = rot_ui::TableModel::thumbnail(grid.model(), row);
        Some((item, grid.model().machine.clone(), art))
    }

    fn on_row_selected(&mut self, ui: &mut Ui, w: WidgetId, key: Option<u64>) {
        let Some(key) = key else {
            self.plex.picked = None;
            return self.show_detail(ui, None);
        };
        let Some((item, machine, art)) = self.pick(ui, w, key) else {
            return;
        };
        let Some(session) = self.plex.link(&machine).map(|l| l.session.clone()) else {
            return;
        };
        self.plex.detail_token += 1;
        let token = self.plex.detail_token;
        let rating = item.rating_key.clone();
        self.plex.picked = Some(Picked {
            item,
            machine,
            full: None,
            audio: None,
            subtitle: None,
            art: art.clone(),
        });
        self.show_detail(ui, art);
        let Some(w) = self.waker.clone() else { return };
        let _ = w.spawn_job("plex-detail", move || {
            Detailed(token, session.metadata(&rating).map_err(|e| e.to_string()))
        });
    }

    fn on_detailed(&mut self, ui: &mut Ui, d: Detailed) {
        if d.0 != self.plex.detail_token {
            return;
        }
        match d.1 {
            Ok(Some(full)) => {
                let art = self.plex.picked.as_mut().map(|p| {
                    p.full = Some(full);
                    p.art.clone()
                });
                self.show_detail(ui, art.flatten());
            }
            Ok(None) => {}
            Err(e) => self.problem(ui, format!("Plex: {e}")),
        }
    }

    fn on_row_activated(&mut self, ui: &mut Ui, w: WidgetId, key: u64) {
        self.on_row_selected(ui, w, Some(key));
        let Some(p) = self.plex.picked.clone() else {
            return;
        };
        match p.item.kind {
            MediaKind::Show | MediaKind::Season => self.plex_open_item(ui),
            _ => self.plex_play(ui, resumable(&p.item)),
        }
    }

    fn plex_open_item(&mut self, ui: &mut Ui) {
        let Some(p) = self.plex.picked.clone() else {
            return;
        };
        let crumb = Crumb {
            title: p.item.title.clone(),
            source: Source::Children(p.machine, Box::new(p.item)),
        };
        self.open_source(ui, crumb, true);
    }

    fn plex_back(&mut self, ui: &mut Ui) {
        if self.plex.stack.len() < 2 {
            return;
        }
        self.plex.stack.pop();
        if let Some(crumb) = self.plex.stack.pop() {
            self.open_source(ui, crumb, true);
        }
    }

    fn plex_choose_streams(&mut self, ui: &mut Ui, audio: Option<usize>, subtitle: Option<usize>) {
        let Some(p) = self.plex.picked.as_mut() else {
            return;
        };
        let Some(full) = p.full.clone() else { return };
        let audio_id = audio.and_then(|i| streams(&full, StreamKind::Audio).get(i).map(|s| s.id));
        let subtitle_id = subtitle.and_then(|i| {
            if i == 0 {
                Some(NO_STREAM)
            } else {
                streams(&full, StreamKind::Subtitle)
                    .get(i - 1)
                    .map(|s| s.id)
            }
        });
        p.audio = audio_id.or(p.audio);
        p.subtitle = subtitle_id.or(p.subtitle);
        let machine = p.machine.clone();
        let Some(part) = full.first_part().map(|(_, part)| part.id) else {
            return;
        };
        let (Some(session), Some(w)) = (
            self.plex.link(&machine).map(|l| l.session.clone()),
            self.waker.clone(),
        ) else {
            return;
        };
        let _ = ui;
        let _ = w.spawn_job("plex-streams", move || {
            Quiet(
                session
                    .select_streams(part, audio_id, subtitle_id)
                    .map_err(|e| e.to_string()),
            )
        });
    }

    fn plex_toggle_watched(&mut self, ui: &mut Ui) {
        let Some(p) = self.plex.picked.clone() else {
            return;
        };
        let (Some(session), Some(w)) = (
            self.plex.link(&p.machine).map(|l| l.session.clone()),
            self.waker.clone(),
        ) else {
            return;
        };
        let item = p.full.as_ref().unwrap_or(&p.item);
        let watched = !item.watched();
        let key = p.item.rating_key.clone();
        if w.spawn_job("plex-watched", move || {
            Marked(
                key.clone(),
                session
                    .scrobble(&key, watched)
                    .map(|()| watched)
                    .map_err(|e| e.to_string()),
            )
        })
        .is_err()
        {
            self.problem(ui, "Cannot reach Plex.");
        }
    }

    fn on_marked(&mut self, ui: &mut Ui, m: Marked) {
        let watched = match m.1 {
            Ok(w) => w,
            Err(e) => return self.problem(ui, format!("Plex: {e}")),
        };
        let patch = |i: &mut Metadata| {
            if i.rating_key == m.0 {
                i.view_count = u32::from(watched);
                i.view_offset = 0;
            }
        };
        for slot in [Slot::Library, Slot::Resume, Slot::Added] {
            ui.update(self.slot_id(slot), |g| {
                g.update(|model| model.items.iter_mut().for_each(patch))
            });
        }
        let art = self.plex.picked.as_mut().map(|p| {
            patch(&mut p.item);
            if let Some(f) = p.full.as_mut() {
                patch(f);
            }
            p.art.clone()
        });
        self.show_detail(ui, art.flatten());
    }

    fn plex_play(&mut self, ui: &mut Ui, resume: bool) {
        let (Some(w), Some(p)) = (self.waker.clone(), self.plex.picked.clone()) else {
            return;
        };
        let Some(session) = self.plex.link(&p.machine).map(|l| l.session.clone()) else {
            return;
        };
        let quality = video_quality(&self.cfg.plex.quality);
        let sid = self.plex.session_id.clone();
        let spawned = w.spawn_job("plex-play", move || {
            let result = session
                .metadata(&p.item.rating_key)
                .map_err(|e| e.to_string())
                .and_then(|full| {
                    full.ok_or_else(|| "The server no longer has this item.".to_owned())
                })
                .and_then(|full| {
                    let resume_ms = if resume && resumable(&full) {
                        full.view_offset
                    } else {
                        0
                    };
                    let choice = Choice {
                        audio: p.audio,
                        subtitle: p.subtitle.filter(|s| *s != NO_STREAM),
                        offset_ms: resume_ms,
                    };
                    let plan = session
                        .plan_video(&full, quality, &choice, &sid)
                        .ok_or_else(|| "This item has no playable file.".to_owned())?;
                    let mut options: Vec<(&'static str, String)> = vec![("ytdl", "no".to_owned())];
                    let direct = plan.delivery == rot_plex::Delivery::Direct;
                    if direct && resume_ms > 0 {
                        options.push(("start", format!("{:.1}", resume_ms as f64 / 1000.0)));
                    }
                    if direct {
                        if let Some(n) = p.audio.and_then(|a| ordinal(&full, StreamKind::Audio, a))
                        {
                            options.push(("aid", n.to_string()));
                        }
                        match p.subtitle {
                            Some(NO_STREAM) => options.push(("sid", "no".to_owned())),
                            Some(id) => {
                                if let Some(n) = ordinal(&full, StreamKind::Subtitle, id) {
                                    options.push(("sid", n.to_string()));
                                }
                            }
                            None => {}
                        }
                    }
                    if let Some(sub) = &plan.external_subtitle {
                        options.push(("sub-files-append", sub.clone()));
                    }
                    Ok(Start {
                        session: session.clone(),
                        item: full,
                        plan,
                        options,
                    })
                });
            Playing(result)
        });
        if spawned.is_err() {
            self.problem(ui, "Cannot start playback.");
        }
    }

    fn plex_started(&mut self, ui: &mut Ui, s: Start) {
        let headers: Vec<String> = s
            .plan
            .headers
            .iter()
            .map(|(k, v)| format!("{k}: {}", v.expose()))
            .collect();
        let mut options = s.options.clone();
        options.push(("http-header-fields", headers.join(",")));
        let url = s.plan.url.clone();
        if !self.attempt(ui, |p| p.load_with(&url, Add::Replace, &options)) {
            return;
        }
        self.plex.now = Some(Now {
            key: s.item.rating_key.clone(),
            duration_ms: s.item.duration,
            scrobbled: false,
            session: s.session,
        });
        self.say(ui, format!("Playing {} from Plex.", s.item.title));
        self.plex_arm();
    }

    fn plex_arm(&mut self) {
        self.plex.tick += 1;
        if let Some(w) = &self.waker {
            w.send_after(TICK_EVERY, Tick(self.plex.tick));
        }
    }

    fn plex_report(&mut self) {
        let Some(now) = &mut self.plex.now else {
            return;
        };
        let (pos, idle, paused) = (self.props.pos, self.props.idle, self.props.pause);
        let state = if idle {
            PlayState::Stopped
        } else if paused {
            PlayState::Paused
        } else {
            PlayState::Playing
        };
        let time_ms = (pos * 1000.0) as u64;
        let finished = now.duration_ms > 0 && pos * 1000.0 / now.duration_ms as f64 >= WATCHED_AT;
        let scrobble = finished && !now.scrobbled;
        now.scrobbled |= finished;
        let (session, key, duration_ms) = (now.session.clone(), now.key.clone(), now.duration_ms);
        let sid = self.plex.session_id.clone();
        let Some(w) = self.waker.clone() else { return };
        let _ = w.spawn_job("plex-timeline", move || {
            if scrobble {
                let _ = session.scrobble(&key, true);
            }
            Quiet(
                session
                    .timeline(&Timeline {
                        key: &key,
                        state,
                        time_ms,
                        duration_ms,
                        queue_item: None,
                        session: &sid,
                    })
                    .map_err(|e| e.to_string()),
            )
        });
        if idle {
            self.plex.now = None;
        } else {
            self.plex_arm();
        }
    }

    pub(super) fn plex_sign_in(&mut self, ui: &mut Ui) {
        let (Some(client), Some(w)) = (self.plex.client.clone(), self.waker.clone()) else {
            return;
        };
        let generation = self.plex.signin.begin();
        let cancel = self.plex.cancel.clone();
        if w.spawn_job("plex-pin", move || {
            signin::offer(&client, generation, &cancel)
        })
        .is_err()
        {
            self.problem(ui, "Cannot start the sign-in.");
        }
    }

    pub(super) fn plex_sign_out(&mut self, ui: &mut Ui) {
        self.plex.signin.cancel();
        self.plex.account = None;
        self.plex.links.clear();
        self.plex.stack.clear();
        self.plex.picked = None;
        if let Ok(mut s) = self.plex.sessions.lock() {
            s.clear();
        }
        self.plex.thumbs.clear();
        if let Some(w) = self.waker.clone() {
            let _ = w.spawn_job("plex-forget", || {
                Quiet(store::forget_token().map_err(|e| e.to_string()))
            });
        }
        if self.page == View::Plex {
            self.show_page(ui, View::Now);
        }
        self.rebuild_nav(ui);
        self.say(ui, "Signed out of Plex.");
    }

    fn signin_step(&mut self, ui: &mut Ui, step: Step) {
        match step {
            Step::Ignore => {}
            Step::Show(offer) => {
                let spec = DeviceCode::new("Sign in to Plex", offer.page(), offer.code())
                    .browser(offer.browser_url())
                    .spec();
                self.plex.signin_dialog = Some(ui.open_dialog(spec));
                self.poll_later(self.plex.signin.generation());
            }
            Step::Poll(offer) => {
                let (Some(client), Some(w)) = (self.plex.client.clone(), self.waker.clone()) else {
                    return;
                };
                let (generation, cancel) =
                    (self.plex.signin.generation(), self.plex.cancel.clone());
                let _ = w.spawn_job("plex-poll", move || {
                    signin::poll(&client, &offer, generation, &cancel)
                });
            }
            Step::Later(generation) => self.poll_later(generation),
            Step::Signed(token) => {
                self.close_signin(ui);
                let saved = Secret::new(token.expose().to_owned());
                if let Some(w) = self.waker.clone() {
                    let _ = w.spawn_job("plex-save", move || {
                        Quiet(store::save_token(&saved).map_err(|e| e.to_string()))
                    });
                }
                self.plex.account = Some(token);
                self.rebuild_nav(ui);
                self.plex_discover(ui);
            }
            Step::Failed(e) => {
                self.close_signin(ui);
                self.problem(ui, format!("Plex sign-in failed: {e}"));
            }
        }
    }

    fn close_signin(&mut self, ui: &mut Ui) {
        if let Some(id) = self.plex.signin_dialog.take() {
            ui.close_dialog(id);
        }
    }

    fn poll_later(&self, generation: u64) {
        if let Some(w) = &self.waker {
            w.send_after(signin::POLL_EVERY, PollDue(generation));
        }
    }

    pub(super) fn plex_dialog_closed(&mut self, id: DialogId, _r: &DialogResult) -> bool {
        if self.plex.signin_dialog == Some(id) {
            self.plex.signin_dialog = None;
            self.plex.signin.cancel();
            return true;
        }
        false
    }

    fn plex_discover(&mut self, ui: &mut Ui) {
        let (Some(client), Some(account), Some(w)) = (
            self.plex.client.clone(),
            self.plex.account.as_ref(),
            self.waker.clone(),
        ) else {
            return;
        };
        let account = Secret::new(account.expose().to_owned());
        let plain = self.cfg.plex.allow_plain_http;
        let cancel = self.plex.cancel.clone();
        if w.spawn_job("plex-servers", move || {
            Servers(
                discovery::servers(&client, &account, plain, &cancel).map_err(|e| e.to_string()),
            )
        })
        .is_err()
        {
            self.problem(ui, "Cannot reach Plex.");
        }
    }

    fn on_servers(&mut self, ui: &mut Ui, s: Servers) {
        let list = match s.0 {
            Ok(l) => l,
            Err(e) => return self.problem(ui, format!("Plex: {e}")),
        };
        let (Some(client), Some(w)) = (self.plex.client.clone(), self.waker.clone()) else {
            return;
        };
        for server in list.into_iter().take(SERVER_LIMIT) {
            let (client, cancel) = (client.clone(), self.plex.cancel.clone());
            let _ = w.spawn_job("plex-connect", move || {
                Linked(
                    discovery::reachable(&client, &server, &cancel)
                        .map_err(|e| format!("{}: {e}", server.name))
                        .and_then(|conn| {
                            let session = Session::new(client, &server, &conn, cancel);
                            let libraries = session
                                .libraries()
                                .map_err(|e| format!("{}: {e}", server.name))?
                                .into_iter()
                                .filter(|l| {
                                    matches!(l.kind, LibraryKind::Movie | LibraryKind::Show)
                                })
                                .collect();
                            Ok(Link { session, libraries })
                        }),
                )
            });
        }
    }

    fn on_linked(&mut self, ui: &mut Ui, l: Linked) {
        match l.0 {
            Ok(link) => {
                if self.plex.account.is_none() {
                    return;
                }
                if let Ok(mut s) = self.plex.sessions.lock() {
                    s.push(link.session.clone());
                }
                self.plex.links.push(link);
                self.rebuild_nav(ui);
            }
            Err(e) => self.problem(ui, format!("Cannot reach {e}")),
        }
    }

    fn on_token(&mut self, ui: &mut Ui, t: Token) {
        match t.0 {
            Ok(Some(token)) => {
                if self.plex.account.is_none() {
                    self.plex.account = Some(token);
                    self.rebuild_nav(ui);
                    self.plex_discover(ui);
                }
            }
            Ok(None) => {}
            Err(e) => self.problem(ui, format!("Cannot read the Plex sign-in: {e}")),
        }
    }

    pub(super) fn sync_quality(&mut self, ui: &mut Ui) {
        let id = video_quality(&self.cfg.plex.quality).id;
        let at = rot_plex::VIDEO_QUALITIES.iter().position(|q| q.id == id);
        ui.update(self.ids.plex.quality, |c| c.set_value(at));
    }

    pub(super) fn plex_event(&mut self, ui: &mut Ui, e: &Event) -> bool {
        let ids = &self.ids.plex;
        match e {
            Event::SelectionChanged(w, i) if *w == self.ids.nav => self.select_nav(ui, *i),
            Event::SelectionChanged(w, i) if *w == ids.quality => {
                if let Some(q) = rot_plex::VIDEO_QUALITIES.get(*i)
                    && let Err(err) = self.component.set("plex.quality", q.id)
                {
                    self.problem(ui, format!("Cannot save the setting: {err:#}"));
                }
            }
            Event::SelectionChanged(w, i) if *w == ids.audio => {
                self.plex_choose_streams(ui, Some(*i), None);
            }
            Event::SelectionChanged(w, i) if *w == ids.subs => {
                self.plex_choose_streams(ui, None, Some(*i));
            }
            Event::Clicked(w) if *w == ids.back => self.plex_back(ui),
            Event::Clicked(w) if *w == ids.play => {
                let resume = self
                    .plex
                    .picked
                    .as_ref()
                    .is_some_and(|p| resumable(p.full.as_ref().unwrap_or(&p.item)));
                self.plex_play(ui, resume);
            }
            Event::Clicked(w) if *w == ids.start_over => self.plex_play(ui, false),
            Event::Clicked(w) if *w == ids.open => self.plex_open_item(ui),
            Event::Clicked(w) if *w == ids.watched => self.plex_toggle_watched(ui),
            Event::RowSelected(w, key) if self.is_poster_grid(*w) => {
                self.on_row_selected(ui, *w, *key);
            }
            Event::RowActivated(w, key) if self.is_poster_grid(*w) => {
                self.on_row_activated(ui, *w, *key);
            }
            _ => return false,
        }
        true
    }

    fn is_poster_grid(&self, w: WidgetId) -> bool {
        [Slot::Library, Slot::Resume, Slot::Added]
            .into_iter()
            .any(|s| self.slot_id(s).id() == w)
    }

    pub(super) fn plex_message(
        &mut self,
        ui: &mut Ui,
        msg: rot_ui::Message,
    ) -> Option<rot_ui::Message> {
        macro_rules! take {
            ($msg:ident, $ty:ty, $handler:ident) => {
                match $msg.downcast::<$ty>() {
                    Ok(m) => {
                        self.$handler(ui, *m);
                        return None;
                    }
                    Err(m) => m,
                }
            };
        }
        let msg = take!(msg, Offered, on_offered);
        let msg = take!(msg, PollDue, on_poll_due);
        let msg = take!(msg, Polled, on_polled);
        let msg = take!(msg, Token, on_token);
        let msg = take!(msg, Servers, on_servers);
        let msg = take!(msg, Linked, on_linked);
        let msg = take!(msg, Chunk, on_chunk);
        let msg = take!(msg, Detailed, on_detailed);
        let msg = take!(msg, Marked, on_marked);
        let msg = take!(msg, Playing, on_playing);
        let msg = take!(msg, Quiet, on_quiet);
        let msg = match msg.downcast::<rot_ui::ThumbReady>() {
            Ok(r) => {
                self.plex.thumbs.store(*r);
                ui.update(self.ids.plex.grid, |_| rot_ui::Change::Paint);
                ui.update(self.ids.plex.resume, |_| rot_ui::Change::Paint);
                ui.update(self.ids.plex.added, |_| rot_ui::Change::Paint);
                return None;
            }
            Err(m) => m,
        };
        match msg.downcast::<Tick>() {
            Ok(t) => {
                if t.0 == self.plex.tick {
                    self.plex_report();
                }
                None
            }
            Err(m) => Some(m),
        }
    }

    fn on_offered(&mut self, ui: &mut Ui, m: Offered) {
        let step = self.plex.signin.offered(m);
        self.signin_step(ui, step);
    }

    fn on_poll_due(&mut self, ui: &mut Ui, d: PollDue) {
        let step = self.plex.signin.due(&d);
        self.signin_step(ui, step);
    }

    fn on_polled(&mut self, ui: &mut Ui, p: Polled) {
        let step = self.plex.signin.polled(p);
        self.signin_step(ui, step);
    }

    fn on_playing(&mut self, ui: &mut Ui, p: Playing) {
        match p.0 {
            Ok(s) => self.plex_started(ui, s),
            Err(e) => self.problem(ui, format!("Plex: {e}")),
        }
    }

    fn on_quiet(&mut self, ui: &mut Ui, q: Quiet) {
        if let Err(e) = q.0 {
            self.problem(ui, format!("Plex: {e}"));
        }
    }
}
