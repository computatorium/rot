use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use rot_core::fmt::count;
use rot_plex::{
    Choice, Client, Library, LibraryKind, MediaKind, Metadata, Pin, PinKind, PlayState, Server,
    Session, Sort, Timeline, VIDEO_QUALITIES, auth, discovery, store,
};
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;
use rot_ui::{
    Align, ButtonRole, DialogBody, DialogButton, DialogId, DialogResult, DialogSpec, DialogWidth,
    Event, Label, Layout, List, ListRow, Tone, Ui, Waker,
};

use super::Media;
use rot_playback::player::Add;
use rot_ui::StatusReport;

const PRODUCT: &str = "Rot Media";
const POLL_EVERY: Duration = Duration::from_secs(2);
const TICK_EVERY: Duration = Duration::from_secs(10);
const PAGES: u32 = 10;
const VISIBLE_ROWS: usize = 14;
const WATCHED_AT: f64 = 0.9;
const RESUME_MIN_MS: u64 = 30_000;
const CODE: u32 = 1;
const BROWSER: u32 = 2;

#[derive(Clone)]
enum Hub {
    Continue,
    OnDeck,
}

#[derive(Clone)]
enum Target {
    SignIn,
    SignOut,
    Quality,
    Server(Server),
    Library(Session, Library),
    Hub(Session, Hub),
    Children(Session, Metadata),
    Play(Session, Metadata),
}

#[derive(Clone)]
struct Row {
    title: String,
    detail: String,
    target: Target,
}

struct Level {
    title: String,
    rows: Vec<Row>,
}

struct Browser {
    id: DialogId,
    list: rot_ui::Id<List>,
    label: rot_ui::Id<Label>,
}

type Slot = Rc<RefCell<Option<(rot_ui::Id<List>, rot_ui::Id<Label>)>>>;

enum Kind {
    Browser(Slot),
    Choice,
    Waiting,
}

struct Now {
    session: Session,
    key: rot_plex::RatingKey,
    duration_ms: u64,
    scrobbled: bool,
}

#[derive(Default)]
pub struct Plex {
    client: Option<Client>,
    account: Option<Secret>,
    servers: Vec<Server>,
    browser: Option<Browser>,
    stack: Vec<Level>,
    quality: usize,
    signin: Option<(Pin, u64)>,
    dialogs: Vec<(DialogId, Kind)>,
    now: Option<Now>,
    tick: u64,
    cancel: CancelToken,
    session_id: String,
}

struct PinMade(Result<Pin, String>);
struct PollDue(u64);
struct Polled(u64, Result<Option<Secret>, String>);
struct Token(Result<Option<Secret>, String>);
struct Servers(Result<Vec<Server>, String>);
struct Loaded {
    title: String,
    result: Result<Vec<Row>, String>,
}
struct Playing(Result<Start, String>);
struct Tick(u64);
struct Quiet(Result<(), String>);

struct Start {
    session: Session,
    item: Metadata,
    plan: rot_plex::Plan,
    resume_ms: u64,
}

fn page_rows(session: &Session, items: Vec<Metadata>) -> Vec<Row> {
    items
        .into_iter()
        .filter_map(|m| {
            let seen = if m.view_count > 0 { "Watched" } else { "" };
            let (detail, target) = match m.kind {
                MediaKind::Movie => (
                    m.year.map(|y| y.to_string()).unwrap_or_default(),
                    Target::Play(session.clone(), m.clone()),
                ),
                MediaKind::Episode => (
                    format!(
                        "S{}E{}  {}",
                        m.parent_index.unwrap_or(0),
                        m.index.unwrap_or(0),
                        m.grandparent_title
                    ),
                    Target::Play(session.clone(), m.clone()),
                ),
                MediaKind::Show | MediaKind::Season => (
                    count(m.leaf_count as usize, "episode", "episodes"),
                    Target::Children(session.clone(), m.clone()),
                ),
                _ => return None,
            };
            let detail = [detail.as_str(), seen]
                .iter()
                .filter(|s| !s.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join("  ");
            Some(Row {
                title: m.title.clone(),
                detail,
                target,
            })
        })
        .collect()
}

fn gather(
    session: &Session,
    mut next: impl FnMut(u32) -> rot_plex::Result<rot_plex::Page>,
) -> Result<Vec<Row>, String> {
    let mut rows = Vec::new();
    let mut start = 0;
    for _ in 0..PAGES {
        let page = next(start).map_err(|e| e.to_string())?;
        let done = page.complete() || page.items.is_empty();
        start += page.items.len() as u32;
        rows.extend(page_rows(session, page.items));
        if done {
            break;
        }
    }
    Ok(rows)
}

fn expand(target: Target, client: Client, cancel: CancelToken) -> Result<Vec<Row>, String> {
    match target {
        Target::Server(server) => {
            let conn =
                discovery::reachable(&client, &server, &cancel).map_err(|e| e.to_string())?;
            let session = Session::new(client, &server, &conn, cancel);
            let mut rows = vec![
                Row {
                    title: "Continue watching".to_owned(),
                    detail: String::new(),
                    target: Target::Hub(session.clone(), Hub::Continue),
                },
                Row {
                    title: "On deck".to_owned(),
                    detail: String::new(),
                    target: Target::Hub(session.clone(), Hub::OnDeck),
                },
            ];
            let libs = session.libraries().map_err(|e| e.to_string())?;
            rows.extend(
                libs.into_iter()
                    .filter(|l| matches!(l.kind, LibraryKind::Movie | LibraryKind::Show))
                    .map(|l| Row {
                        title: l.title.clone(),
                        detail: String::new(),
                        target: Target::Library(session.clone(), l),
                    }),
            );
            Ok(rows)
        }
        Target::Library(s, l) => {
            let kind = if l.kind == LibraryKind::Show {
                MediaKind::Show
            } else {
                MediaKind::Movie
            };
            gather(&s, |start| s.items(&l, kind, Sort::Title, start))
        }
        Target::Hub(s, h) => {
            let items = match h {
                Hub::Continue => s.continue_watching(),
                Hub::OnDeck => s.on_deck(),
            }
            .map_err(|e| e.to_string())?;
            Ok(page_rows(&s, items))
        }
        Target::Children(s, m) => gather(&s, |start| s.children(&m.rating_key, start)),
        _ => Ok(Vec::new()),
    }
}

impl Plex {
    fn root(&self) -> Level {
        let account = if self.account.is_some() {
            ("Sign out of Plex", Target::SignOut)
        } else {
            ("Sign in to Plex…", Target::SignIn)
        };
        let quality = VIDEO_QUALITIES
            .get(self.quality)
            .map_or("", |q| q.label)
            .to_owned();
        let mut rows = vec![
            Row {
                title: account.0.to_owned(),
                detail: String::new(),
                target: account.1,
            },
            Row {
                title: "Streaming quality".to_owned(),
                detail: quality,
                target: Target::Quality,
            },
        ];
        rows.extend(self.servers.iter().map(|s| Row {
            title: s.name.clone(),
            detail: if s.owned { "Yours" } else { "Shared" }.to_owned(),
            target: Target::Server(s.clone()),
        }));
        Level {
            title: "Plex".to_owned(),
            rows,
        }
    }

    fn current(&self) -> Option<&Level> {
        self.stack.last()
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
        self.plex.session_id = format!("rot-media-{}-{}", std::process::id(), rot_core::fmt::now());
        let _ = waker.spawn_job("plex-token", || {
            Token(store::load_token().map_err(|e| e.to_string()))
        });
    }

    pub(super) fn plex_open(&mut self, ui: &mut Ui) {
        if self.plex.browser.is_some() {
            return;
        }
        let slot: Slot = Rc::new(RefCell::new(None));
        let held = slot.clone();
        let spec = DialogSpec::new(
            "Plex",
            DialogBody::Custom(Box::new(move |ui, body| {
                let label = ui.add(
                    body,
                    Label::new("Plex").tone(Tone::Muted),
                    Layout::default(),
                );
                let list = ui.add(
                    body,
                    List::new(Vec::new()).visible_rows(VISIBLE_ROWS),
                    Layout::default().grow(1.0).align(Align::Stretch),
                );
                *held.borrow_mut() = Some((list, label));
            })),
        )
        .modal(false)
        .width(DialogWidth::Wide)
        .button(DialogButton::new(0, "Close", ButtonRole::Cancel));
        let id = ui.open_dialog(spec);
        self.plex.dialogs.push((id, Kind::Browser(slot)));
        let root = self.plex.root();
        self.plex.stack = vec![root];
        if self.plex.servers.is_empty() {
            self.plex_discover(ui);
        }
    }

    fn plex_bind(&mut self, id: DialogId) {
        if self.plex.browser.is_some() {
            return;
        }
        let found = self.plex.dialogs.iter().find_map(|(d, k)| match k {
            Kind::Browser(s) if *d == id => s.borrow().map(|(l, lab)| (l, lab)),
            _ => None,
        });
        if let Some((list, label)) = found {
            self.plex.browser = Some(Browser { id, list, label });
        }
    }

    fn plex_show(&mut self, ui: &mut Ui) {
        let Some(b) = &self.plex.browser else { return };
        let Some(level) = self.plex.current() else {
            return;
        };
        let mut rows: Vec<ListRow> = Vec::new();
        if self.plex.stack.len() > 1 {
            rows.push(ListRow::new("..").icon("go-up"));
        }
        rows.extend(
            level
                .rows
                .iter()
                .map(|r| ListRow::new(r.title.clone()).detail(r.detail.clone())),
        );
        let crumbs = self
            .plex
            .stack
            .iter()
            .map(|l| l.title.as_str())
            .collect::<Vec<_>>()
            .join(" / ");
        let (list, label) = (b.list, b.label);
        ui.update_dialog(b.id, move |dui| {
            dui.update(list, |l| l.set_rows(rows));
            dui.update(label, |l| l.set_text(crumbs));
        });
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
        let cancel = self.plex.cancel.clone();
        if w.spawn_job("plex-servers", move || {
            Servers(
                discovery::servers(&client, &account, false, &cancel).map_err(|e| e.to_string()),
            )
        })
        .is_err()
        {
            self.problem(ui, "Cannot reach Plex.");
        }
    }

    fn plex_load(&mut self, ui: &mut Ui, title: String, target: Target) {
        let (Some(client), Some(w)) = (self.plex.client.clone(), self.waker.clone()) else {
            return;
        };
        let cancel = self.plex.cancel.clone();
        if w.spawn_job("plex-load", move || Loaded {
            title,
            result: expand(target, client, cancel),
        })
        .is_err()
        {
            self.problem(ui, "Cannot load the list.");
        }
    }

    fn plex_activated(&mut self, ui: &mut Ui, index: usize) {
        let up = self.plex.stack.len() > 1;
        if up && index == 0 {
            self.plex.stack.pop();
            if self.plex.stack.len() == 1 {
                let root = self.plex.root();
                self.plex.stack = vec![root];
            }
            return self.plex_show(ui);
        }
        let at = index - usize::from(up);
        let Some(row) = self.plex.current().and_then(|l| l.rows.get(at)).cloned() else {
            return;
        };
        match row.target {
            Target::SignIn => self.plex_choose(ui),
            Target::SignOut => self.plex_sign_out(ui),
            Target::Quality => {
                self.plex.quality = (self.plex.quality + 1) % VIDEO_QUALITIES.len();
                let root = self.plex.root();
                if let Some(first) = self.plex.stack.first_mut() {
                    *first = root;
                }
                self.plex_show(ui);
            }
            Target::Play(s, m) => self.plex_play(ui, s, m),
            target => self.plex_load(ui, row.title, target),
        }
    }

    fn plex_choose(&mut self, ui: &mut Ui) {
        let spec = DialogSpec::new(
            "Sign in to Plex",
            DialogBody::Text(format!(
                "Use a code to sign in at {} from any device, or sign in with your browser.",
                rot_plex::LINK_PAGE
            )),
        )
        .button(DialogButton::new(0, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(CODE, "Use a code", ButtonRole::Secondary))
        .button(DialogButton::new(
            BROWSER,
            "Sign in with browser",
            ButtonRole::Primary,
        ));
        let id = ui.open_dialog(spec);
        self.plex.dialogs.push((id, Kind::Choice));
    }

    fn plex_sign_out(&mut self, ui: &mut Ui) {
        self.plex.account = None;
        self.plex.servers.clear();
        if let Some(w) = self.waker.clone() {
            let _ = w.spawn_job("plex-forget", || {
                Quiet(store::forget_token().map_err(|e| e.to_string()))
            });
        }
        let root = self.plex.root();
        self.plex.stack = vec![root];
        self.plex_show(ui);
    }

    fn plex_play(&mut self, ui: &mut Ui, session: Session, item: Metadata) {
        let Some(w) = self.waker.clone() else { return };
        let quality = VIDEO_QUALITIES.get(self.plex.quality).copied();
        let sid = self.plex.session_id.clone();
        let Some(quality) = quality else {
            return;
        };
        let spawned = w.spawn_job("plex-play", move || {
            let result = session
                .metadata(&item.rating_key)
                .map_err(|e| e.to_string())
                .and_then(|full| {
                    full.ok_or_else(|| "The server no longer has this item.".to_owned())
                })
                .and_then(|full| {
                    let resume_ms = if full.view_offset > RESUME_MIN_MS
                        && full.view_offset + RESUME_MIN_MS < full.duration
                    {
                        full.view_offset
                    } else {
                        0
                    };
                    let choice = Choice {
                        offset_ms: resume_ms,
                        ..Choice::default()
                    };
                    session
                        .plan_video(&full, quality, &choice, &sid)
                        .map(|plan| Start {
                            session: session.clone(),
                            item: full,
                            plan,
                            resume_ms,
                        })
                        .ok_or_else(|| "This item has no playable file.".to_owned())
                });
            Playing(result)
        });
        if spawned.is_err() {
            self.problem(ui, "Cannot start playback.");
        }
    }

    fn plex_started(&mut self, ui: &mut Ui, s: Start) {
        let direct = s.plan.delivery == rot_plex::Delivery::Direct;
        let headers: Vec<String> = s
            .plan
            .headers
            .iter()
            .map(|(k, v)| format!("{k}: {}", v.expose()))
            .collect();
        let mut options: Vec<(&str, String)> = vec![
            ("ytdl", "no".to_owned()),
            ("http-header-fields", headers.join(",")),
        ];
        if direct && s.resume_ms > 0 {
            options.push(("start", format!("{:.1}", s.resume_ms as f64 / 1000.0)));
        }
        if let Some(sub) = &s.plan.external_subtitle {
            options.push(("sub-files-append", sub.clone()));
        }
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
        if let Some(b) = self.plex.browser.take() {
            ui.close_dialog(b.id);
            self.plex.dialogs.retain(|(d, _)| *d != b.id);
        }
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

    pub(super) fn plex_dialog_closed(
        &mut self,
        ui: &mut Ui,
        id: DialogId,
        r: &DialogResult,
    ) -> bool {
        let Some(at) = self.plex.dialogs.iter().position(|(d, _)| *d == id) else {
            return false;
        };
        let (_, kind) = self.plex.dialogs.swap_remove(at);
        match kind {
            Kind::Browser(_) => {
                self.plex.browser = None;
            }
            Kind::Waiting => self.plex.signin = None,
            Kind::Choice => {
                let pin_kind = match r.button {
                    Some(CODE) => PinKind::Link,
                    Some(BROWSER) => PinKind::Browser,
                    _ => return true,
                };
                let (Some(client), Some(w)) = (self.plex.client.clone(), self.waker.clone()) else {
                    return true;
                };
                let cancel = self.plex.cancel.clone();
                if w.spawn_job("plex-pin", move || {
                    PinMade(auth::create_pin(&client, pin_kind, &cancel).map_err(|e| e.to_string()))
                })
                .is_err()
                {
                    self.problem(ui, "Cannot start the sign-in.");
                }
            }
        }
        true
    }

    pub(super) fn plex_dialog_event(&mut self, ui: &mut Ui, id: DialogId, e: &Event) -> bool {
        if !self.plex.dialogs.iter().any(|(d, _)| *d == id) {
            return false;
        }
        self.plex_bind(id);
        if let (Event::Activated(w, i), Some(b)) = (e, &self.plex.browser)
            && *w == b.list
        {
            self.plex_activated(ui, *i);
        }
        true
    }

    fn plex_pin(&mut self, ui: &mut Ui, p: PinMade) {
        let pin = match p.0 {
            Ok(p) => p,
            Err(e) => return self.problem(ui, format!("Plex sign-in failed: {e}")),
        };
        let text = match pin.kind {
            PinKind::Link => format!(
                "Go to {} and enter the code\n\n{}\n\nThis window closes when you are signed in.",
                rot_plex::LINK_PAGE,
                pin.code
            ),
            PinKind::Browser => {
                if let Some(client) = &self.plex.client
                    && let Err(e) = rot_desktop::launch::open_uri(&auth::auth_url(client, &pin))
                {
                    self.problem(ui, format!("Cannot open the browser: {e}"));
                }
                "Finish signing in in your browser. This window closes when you are signed in."
                    .to_owned()
            }
        };
        let spec = DialogSpec::new("Plex sign-in", DialogBody::Text(text))
            .button(DialogButton::new(0, "Cancel", ButtonRole::Cancel));
        let id = ui.open_dialog(spec);
        self.plex.dialogs.push((id, Kind::Waiting));
        let generation = self.plex.signin.as_ref().map_or(1, |s| s.1 + 1);
        self.plex.signin = Some((pin, generation));
        if let Some(w) = &self.waker {
            w.send_after(POLL_EVERY, PollDue(generation));
        }
    }

    fn plex_poll_due(&mut self, ui: &mut Ui, d: PollDue) {
        let Some((pin, generation)) = self.plex.signin.clone().filter(|s| s.1 == d.0) else {
            return;
        };
        let (Some(client), Some(w)) = (self.plex.client.clone(), self.waker.clone()) else {
            return;
        };
        let cancel = self.plex.cancel.clone();
        if w.spawn_job("plex-poll", move || {
            Polled(
                generation,
                auth::poll_pin(&client, &pin, &cancel).map_err(|e| e.to_string()),
            )
        })
        .is_err()
        {
            self.problem(ui, "Cannot check the sign-in.");
        }
    }

    fn plex_polled(&mut self, ui: &mut Ui, p: Polled) {
        if self.plex.signin.as_ref().is_none_or(|s| s.1 != p.0) {
            return;
        }
        match p.1 {
            Ok(None) => {
                if let Some(w) = &self.waker {
                    w.send_after(POLL_EVERY, PollDue(p.0));
                }
            }
            Ok(Some(token)) => {
                self.plex.signin = None;
                self.plex_close_waiting(ui);
                let saved = Secret::new(token.expose().to_owned());
                if let Some(w) = self.waker.clone() {
                    let _ = w.spawn_job("plex-save", move || {
                        Quiet(store::save_token(&saved).map_err(|e| e.to_string()))
                    });
                }
                self.plex.account = Some(token);
                self.plex_discover(ui);
                self.plex_refresh_root(ui);
            }
            Err(e) => {
                self.plex.signin = None;
                self.plex_close_waiting(ui);
                self.problem(ui, format!("Plex sign-in failed: {e}"));
            }
        }
    }

    fn plex_close_waiting(&mut self, ui: &mut Ui) {
        let ids: Vec<DialogId> = self
            .plex
            .dialogs
            .iter()
            .filter(|(_, k)| matches!(k, Kind::Waiting))
            .map(|(d, _)| *d)
            .collect();
        self.plex
            .dialogs
            .retain(|(_, k)| !matches!(k, Kind::Waiting));
        for d in ids {
            ui.close_dialog(d);
        }
    }

    fn plex_refresh_root(&mut self, ui: &mut Ui) {
        if self.plex.stack.len() <= 1 {
            let root = self.plex.root();
            self.plex.stack = vec![root];
            self.plex_show(ui);
        }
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
        let msg = take!(msg, PinMade, plex_pin);
        let msg = take!(msg, PollDue, plex_poll_due);
        let msg = take!(msg, Polled, plex_polled);
        let msg = take!(msg, Token, plex_token);
        let msg = take!(msg, Servers, plex_servers);
        let msg = take!(msg, Loaded, plex_loaded);
        let msg = take!(msg, Playing, plex_playing);
        let msg = take!(msg, Quiet, plex_quiet);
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

    fn plex_token(&mut self, ui: &mut Ui, t: Token) {
        match t.0 {
            Ok(Some(token)) => {
                if self.plex.account.is_none() {
                    self.plex.account = Some(token);
                    if self.plex.browser.is_some() {
                        self.plex_discover(ui);
                    }
                }
            }
            Ok(None) => {}
            Err(e) => self.problem(ui, format!("Cannot read the Plex sign-in: {e}")),
        }
    }

    fn plex_servers(&mut self, ui: &mut Ui, s: Servers) {
        match s.0 {
            Ok(list) => {
                self.plex.servers = list;
                self.plex_refresh_root(ui);
            }
            Err(e) => self.problem(ui, format!("Plex: {e}")),
        }
    }

    fn plex_loaded(&mut self, ui: &mut Ui, l: Loaded) {
        match l.result {
            Ok(rows) => {
                self.plex.stack.push(Level {
                    title: l.title,
                    rows,
                });
                self.plex_show(ui);
            }
            Err(e) => self.problem(ui, format!("Plex: {e}")),
        }
    }

    fn plex_playing(&mut self, ui: &mut Ui, p: Playing) {
        match p.0 {
            Ok(s) => self.plex_started(ui, s),
            Err(e) => self.problem(ui, format!("Plex: {e}")),
        }
    }

    fn plex_quiet(&mut self, ui: &mut Ui, q: Quiet) {
        if let Err(e) = q.0 {
            self.problem(ui, format!("Plex: {e}"));
        }
    }
}
