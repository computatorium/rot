use std::sync::Arc;

use rot_core::fmt::count;
use rot_plex::signin::{self, Offered, PollDue, Polled, Step};
use rot_plex::{
    DownloadCache, Metadata, PlayState, RatingKey, Session, Timeline, discovery, store,
};
use rot_sys::secret::Secret;
use rot_ui::{DeviceCode, DialogId, Ui, Waker};

use super::{Corpus, Music, Pending, Place, PlexInfo, Scope};
use crate::library::TrackId;
use crate::models::QueueItem;
use crate::msg::{
    PlexCached, PlexConnected, PlexDownloaded, PlexFetched, PlexPlaylistItems, PlexPlaylists,
    PlexQueue, PlexServers, PlexSimilar, PlexToken, Said,
};
use crate::plexlib;
use crate::source::{Origin, PlexSource};
use crate::view::{Sort, base_ranks};

const PRODUCT: &str = "Rot Music";
const SIMILAR_LIMIT: u32 = 100;
const SERVER_LIMIT: usize = 16;
const DOWNLOAD_MAX: u64 = 4 << 30;

fn rating_of(tenths: u32) -> Option<rot_plex::model::Rating> {
    u8::try_from(tenths)
        .ok()
        .filter(|t| *t > 0)
        .and_then(rot_plex::model::Rating::new)
}

impl Music {
    pub(super) fn start_plex(&mut self, ui: &mut Ui, waker: &Waker) {
        match rot_plex::client::Client::load(PRODUCT) {
            Ok(c) => self.client = Some(c),
            Err(e) => return self.problem(ui, format!("Plex is unavailable: {e}")),
        }
        let w = waker.clone();
        let _ = w.spawn_job("plex-token", || {
            PlexToken(store::load_token().map_err(|e| e.to_string()))
        });
        self.arm_timeline();
    }

    pub(super) fn plex_sign_in(&mut self, ui: &mut Ui) {
        let (Some(client), Some(w)) = (self.client.clone(), self.waker.clone()) else {
            return;
        };
        let generation = self.signin.begin();
        let cancel = self.cancel.clone();
        let r = w.spawn_job("plex-pin", move || {
            signin::offer(&client, generation, &cancel)
        });
        if r.is_err() {
            self.problem(ui, "Cannot start the sign-in.");
        }
    }

    fn signin_step(&mut self, ui: &mut Ui, step: Step) {
        match step {
            Step::Ignore => {}
            Step::Show(offer) => {
                let spec = DeviceCode::new("Sign in to Plex", offer.page(), offer.code())
                    .browser(offer.browser_url())
                    .spec();
                self.pending(ui, spec, Pending::PlexSignIn);
                self.poll_later(self.signin.generation());
            }
            Step::Poll(offer) => {
                let (Some(client), Some(w)) = (self.client.clone(), self.waker.clone()) else {
                    return;
                };
                let (generation, cancel) = (self.signin.generation(), self.cancel.clone());
                let r = w.spawn_job("plex-poll", move || {
                    signin::poll(&client, &offer, generation, &cancel)
                });
                if r.is_err() {
                    self.problem(ui, "Cannot check the sign-in.");
                }
            }
            Step::Later(generation) => self.poll_later(generation),
            Step::Signed(token) => {
                self.close_signin_dialog(ui);
                let Some(w) = self.waker.clone() else { return };
                let saved = Secret::new(token.expose().to_owned());
                let _ = w.spawn_job("plex-save", move || {
                    PlexToken(
                        store::save_token(&saved)
                            .map(|()| Some(saved))
                            .map_err(|e| e.to_string()),
                    )
                });
                self.account = Some(token);
                self.plex_refresh(ui);
            }
            Step::Failed(e) => {
                self.close_signin_dialog(ui);
                self.problem(ui, format!("Plex sign-in failed: {e}"));
            }
        }
    }

    fn poll_later(&self, generation: u64) {
        if let Some(w) = &self.waker {
            w.send_after(signin::POLL_EVERY, PollDue(generation));
        }
    }

    fn on_offered(&mut self, ui: &mut Ui, m: Offered) {
        let step = self.signin.offered(m);
        self.signin_step(ui, step);
    }

    fn on_poll_due(&mut self, ui: &mut Ui, d: PollDue) {
        let step = self.signin.due(&d);
        self.signin_step(ui, step);
    }

    fn on_polled(&mut self, ui: &mut Ui, p: Polled) {
        let step = self.signin.polled(p);
        self.signin_step(ui, step);
    }

    fn close_signin_dialog(&mut self, ui: &mut Ui) {
        let ids: Vec<DialogId> = self
            .tags_dialogs
            .iter()
            .filter(|(_, p)| matches!(p, Pending::PlexSignIn))
            .map(|(d, _)| *d)
            .collect();
        self.tags_dialogs
            .retain(|(_, p)| !matches!(p, Pending::PlexSignIn));
        for d in ids {
            ui.close_dialog(d);
        }
    }

    pub(super) fn plex_dialog(&mut self, tag: &Pending) -> bool {
        match tag {
            Pending::PlexSignIn => {
                self.signin.cancel();
                true
            }
            _ => false,
        }
    }

    pub(super) fn plex_sign_out(&mut self, ui: &mut Ui) {
        self.account = None;
        self.signin.cancel();
        let Some(w) = self.waker.clone() else { return };
        let _ = w.spawn_job("plex-forget", || {
            Said(
                store::forget_token()
                    .map(|()| "Signed out of Plex.".to_owned())
                    .map_err(|e| e.to_string()),
            )
        });
        self.corpora.retain(|c| c.plex.is_none());
        self.plex_playlists.clear();
        self.entry = 0;
        self.rebuild_nav(ui);
        self.select_entry(ui, 0);
    }

    pub(super) fn plex_refresh(&mut self, ui: &mut Ui) {
        let (Some(client), Some(account), Some(w)) = (
            self.client.clone(),
            self.account.as_ref(),
            self.waker.clone(),
        ) else {
            return self.say(ui, "Sign in to Plex first.");
        };
        let account = Secret::new(account.expose().to_owned());
        let cancel = self.cancel.clone();
        let plain = self.cfg.plex.allow_plain_http;
        let r = w.spawn_job("plex-servers", move || {
            PlexServers(
                discovery::servers(&client, &account, plain, &cancel).map_err(|e| e.to_string()),
            )
        });
        if r.is_err() {
            self.problem(ui, "Cannot reach Plex.");
        } else {
            self.say(ui, "Looking for Plex servers.");
        }
    }

    fn on_servers(&mut self, ui: &mut Ui, s: PlexServers) {
        let servers = match s.0 {
            Ok(s) => s,
            Err(e) => return self.problem(ui, format!("Plex: {e}")),
        };
        if servers.is_empty() {
            return self.say(ui, "No Plex servers found on this account.");
        }
        let (Some(client), Some(w)) = (self.client.clone(), self.waker.clone()) else {
            return;
        };
        for server in servers.into_iter().take(SERVER_LIMIT) {
            let (client, cancel, w) = (client.clone(), self.cancel.clone(), w.clone());
            let name = server.name.clone();
            let _ = w.spawn_job("plex-connect", move || {
                let result = discovery::reachable(&client, &server, &cancel)
                    .map(|c| Session::new(client, &server, &c, cancel))
                    .and_then(|s| {
                        let libs: Vec<_> = s
                            .libraries()?
                            .into_iter()
                            .filter(|l| l.kind == rot_plex::LibraryKind::Music)
                            .collect();
                        let lists = if libs.is_empty() {
                            Vec::new()
                        } else {
                            s.playlists(true)?
                        };
                        Ok((s, libs, lists))
                    })
                    .map_err(|e| e.to_string());
                PlexConnected {
                    server: name,
                    result,
                }
            });
        }
    }

    fn make_source(&self, session: &Session) -> PlexSource {
        PlexSource {
            session: session.clone(),
            quality: self.cfg.quality(),
            album_gain: self.cfg.album_gain(),
            gain_enabled: self.cfg.playback.replaygain != crate::config::GainMode::Off,
            cache: DownloadCache::open(self.cfg.download_limit_bytes()).ok(),
        }
    }

    fn on_connected(&mut self, ui: &mut Ui, c: PlexConnected) {
        let (session, libs, lists) = match c.result {
            Ok(r) => r,
            Err(e) => return self.problem(ui, format!("Cannot use {}: {e}", c.server)),
        };
        let machine = session.machine_id().to_owned();
        self.corpora
            .retain(|x| x.plex.as_ref().is_none_or(|p| p.machine != machine));
        self.plex_playlists
            .retain(|(i, _)| self.corpora.get(*i).is_some_and(|c| c.plex.is_none()));
        let first = self.corpora.len();
        for lib in libs {
            let title = format!("{} / {}", session.name(), lib.title);
            let source = self.make_source(&session);
            self.corpora.push(Corpus {
                name: title,
                source: Box::new(source),
                lib: Arc::new(crate::library::Library::default()),
                ranks: Arc::new(Vec::new()),
                plex: Some(PlexInfo {
                    machine: machine.clone(),
                    library: lib.clone(),
                    session: session.clone(),
                }),
            });
            self.load_plex_corpus(session.clone(), lib);
        }
        for md in lists {
            self.plex_playlists.push((first, md));
        }
        self.rebuild_nav(ui);
    }

    fn load_plex_corpus(&mut self, session: Session, lib: rot_plex::Library) {
        let Some(w) = self.waker.clone() else { return };
        let album_gain = self.cfg.album_gain();
        let machine = session.machine_id().to_owned();
        let key = lib.key.clone();
        let progress = w.clone();
        let _ = w.clone().spawn_job("plex-library", move || {
            let name = plexlib::name(&machine, &key);
            let cached = crate::library::load(&name);
            if !cached.is_empty() {
                let ranks = base_ranks(&cached);
                w.send(PlexCached {
                    machine: machine.clone(),
                    library: key.clone(),
                    lib: cached,
                    ranks,
                });
            }
            let report = |p| {
                progress.send_latest("music.plex.progress", crate::msg::ScanProgress(p));
            };
            let result = plexlib::fetch(&session, &lib, album_gain, &report)
                .map_err(|e| e.to_string())
                .map(|mut l| {
                    let _ = crate::library::save(&name, &mut l);
                    let ranks = base_ranks(&l);
                    (l, ranks)
                });
            PlexFetched {
                machine,
                library: key,
                result,
            }
        });
    }

    fn corpus_of(&self, machine: &str, library: &str) -> Option<usize> {
        self.corpora.iter().position(|c| {
            c.plex
                .as_ref()
                .is_some_and(|p| p.machine == machine && p.library.key == library)
        })
    }

    fn set_corpus(
        &mut self,
        ui: &mut Ui,
        at: usize,
        lib: crate::library::Library,
        ranks: Vec<u32>,
    ) {
        if let Some(c) = self.corpora.get_mut(at) {
            c.lib = Arc::new(lib);
            c.ranks = Arc::new(ranks);
        }
        self.rebuild_nav(ui);
        if self.browse.corpus == at {
            self.refresh_view(ui);
        }
    }

    fn on_cached(&mut self, ui: &mut Ui, c: PlexCached) {
        if let Some(at) = self.corpus_of(&c.machine, &c.library)
            && self.corpora.get(at).is_some_and(|x| x.lib.is_empty())
        {
            self.set_corpus(ui, at, c.lib, c.ranks);
        }
    }

    fn on_fetched(&mut self, ui: &mut Ui, f: PlexFetched) {
        let Some(at) = self.corpus_of(&f.machine, &f.library) else {
            return;
        };
        match f.result {
            Ok((lib, ranks)) => {
                ui.update(self.ids.status, |s| s.set_progress(None));
                self.set_corpus(ui, at, lib, ranks);
            }
            Err(e) => self.problem(ui, format!("Plex library: {e}")),
        }
    }

    pub(super) fn apply_quality(&mut self) {
        let quality = self.cfg.quality();
        let gain = self.cfg.album_gain();
        let gain_enabled = self.cfg.playback.replaygain != crate::config::GainMode::Off;
        let limit = self.cfg.download_limit_bytes();
        for c in &mut self.corpora {
            if let Some(p) = &c.plex {
                c.source = Box::new(PlexSource {
                    session: p.session.clone(),
                    quality,
                    album_gain: gain,
                    gain_enabled,
                    cache: DownloadCache::open(limit).ok(),
                });
            }
        }
    }

    fn plex_selection(&self, ui: &Ui) -> Option<(usize, Vec<RatingKey>)> {
        let (corpus, ids) = self.scoped(ui);
        let c = self.corpora.get(corpus)?;
        c.plex.as_ref()?;
        let keys: Vec<RatingKey> = ids
            .iter()
            .filter_map(|i| c.lib.track(TrackId(*i)))
            .map(|t| RatingKey(t.text(t.rec.remote).to_owned()))
            .collect();
        Some((corpus, keys))
    }

    fn session_of(&self, corpus: usize) -> Option<Session> {
        self.corpora
            .get(corpus)?
            .plex
            .as_ref()
            .map(|p| p.session.clone())
    }

    pub(super) fn plex_radio(&mut self, ui: &mut Ui) {
        let Some((corpus, keys)) = self.plex_selection(ui) else {
            return self.say(ui, "Select a Plex track to start a radio from.");
        };
        let (Some(seed), Some(session), Some(w)) = (
            keys.first().cloned(),
            self.session_of(corpus),
            self.waker.clone(),
        ) else {
            return;
        };
        let server = session.machine_id().to_owned();
        let _ = w.spawn_job("plex-radio", move || PlexQueue {
            place: Place::Replace,
            server,
            result: session.radio(&seed).map_err(|e| e.to_string()),
        });
    }

    pub(super) fn plex_similar(&mut self, ui: &mut Ui) {
        let Some((corpus, keys)) = self.plex_selection(ui) else {
            return self.say(ui, "Select a Plex track to find similar music.");
        };
        let (Some(seed), Some(session), Some(w)) = (
            keys.first().cloned(),
            self.session_of(corpus),
            self.waker.clone(),
        ) else {
            return;
        };
        let server = session.machine_id().to_owned();
        let _ = w.spawn_job("plex-similar", move || PlexSimilar {
            server,
            result: session
                .similar(&seed, SIMILAR_LIMIT)
                .map_err(|e| e.to_string()),
        });
    }

    fn ids_for(&self, server: &str, items: &[Metadata]) -> Option<(usize, Vec<u32>)> {
        let at = self
            .corpora
            .iter()
            .position(|c| c.plex.as_ref().is_some_and(|p| p.machine == server))?;
        let c = self.corpora.get(at)?;
        let wanted: std::collections::HashMap<&str, usize> = items
            .iter()
            .enumerate()
            .map(|(i, m)| (m.rating_key.as_str(), i))
            .collect();
        let mut found: Vec<(usize, u32)> = c
            .lib
            .tracks()
            .filter_map(|t| wanted.get(t.text(t.rec.remote)).map(|i| (*i, t.id.0)))
            .collect();
        found.sort_unstable();
        Some((at, found.into_iter().map(|(_, id)| id).collect()))
    }

    fn on_queue(&mut self, ui: &mut Ui, q: PlexQueue) {
        match q.result {
            Ok(pq) => match self.ids_for(&q.server, &pq.items) {
                Some((corpus, ids)) => self.play_ids(ui, corpus, &ids, q.place),
                None => self.say(ui, "The radio tracks are not in the loaded library yet."),
            },
            Err(e) => self.problem(ui, format!("Plex radio: {e}")),
        }
    }

    fn on_similar(&mut self, ui: &mut Ui, s: PlexSimilar) {
        match s.result {
            Ok(items) => match self.ids_for(&s.server, &items) {
                Some((corpus, ids)) if !ids.is_empty() => {
                    self.open_scope(ui, corpus, Scope::Ids(ids), Some(Sort::default()), None);
                    self.show_page(ui, super::Page::Library);
                }
                _ => self.say(ui, "No similar tracks found."),
            },
            Err(e) => self.problem(ui, format!("Plex similar: {e}")),
        }
    }

    pub(super) fn load_plex_playlist(
        &mut self,
        ui: &mut Ui,
        corpus: usize,
        key: RatingKey,
        title: String,
    ) {
        let (Some(session), Some(w)) = (self.session_of(corpus), self.waker.clone()) else {
            return;
        };
        let r = w.spawn_job("plex-playlist", move || {
            let mut items = Vec::new();
            let mut start = 0;
            let result = loop {
                match session.playlist_items(&key, start) {
                    Ok(p) => {
                        let done = p.complete() || p.items.is_empty();
                        start += p.items.len() as u32;
                        items.extend(p.items);
                        if done {
                            break Ok(items);
                        }
                    }
                    Err(e) => break Err(e.to_string()),
                }
            };
            PlexPlaylistItems {
                corpus,
                title,
                result,
            }
        });
        if r.is_err() {
            self.problem(ui, "Cannot load the playlist.");
        }
    }

    fn on_playlist_items(&mut self, ui: &mut Ui, p: PlexPlaylistItems) {
        match p.result {
            Ok(items) => {
                let server = self
                    .session_of(p.corpus)
                    .map(|s| s.machine_id().to_owned())
                    .unwrap_or_default();
                let ids = self
                    .ids_for(&server, &items)
                    .map(|(_, i)| i)
                    .unwrap_or_default();
                self.open_scope(ui, p.corpus, Scope::Ids(ids), Some(Sort::default()), None);
                self.show_page(ui, super::Page::Library);
            }
            Err(e) => self.problem(ui, format!("Cannot load {}: {e}", p.title)),
        }
    }

    pub(super) fn plex_delete_playlist(&mut self, corpus: usize, key: RatingKey) {
        let (Some(session), Some(w)) = (self.session_of(corpus), self.waker.clone()) else {
            return;
        };
        let server = session.machine_id().to_owned();
        let _ = w.clone().spawn_job("plex-playlist-delete", move || {
            if let Err(e) = session.delete_playlist(&key) {
                return PlexPlaylists {
                    machine: server,
                    result: Err(e.to_string()),
                };
            }
            PlexPlaylists {
                machine: server,
                result: session.playlists(true).map_err(|e| e.to_string()),
            }
        });
    }

    pub(super) fn plex_add_to_playlist(
        &mut self,
        ui: &mut Ui,
        _list_corpus: usize,
        key: RatingKey,
        title: String,
        corpus: usize,
        ids: Vec<u32>,
    ) {
        let Some((_, keys)) = self.plex_selection(ui) else {
            return self.say(ui, "Only Plex tracks can go in a Plex playlist.");
        };
        let _ = (corpus, ids);
        let (Some(session), Some(w)) = (self.session_of(corpus), self.waker.clone()) else {
            return;
        };
        let _ = w.spawn_job("plex-playlist-add", move || {
            Said(
                session
                    .add_to_playlist(&key, &keys)
                    .map(|()| format!("Added to {title}."))
                    .map_err(|e| e.to_string()),
            )
        });
    }

    fn on_playlists(&mut self, ui: &mut Ui, p: PlexPlaylists) {
        match p.result {
            Ok(lists) => {
                let at = self
                    .corpora
                    .iter()
                    .position(|c| c.plex.as_ref().is_some_and(|x| x.machine == p.machine))
                    .unwrap_or(0);
                self.plex_playlists.retain(|(i, _)| *i != at);
                self.plex_playlists
                    .extend(lists.into_iter().map(|m| (at, m)));
                self.rebuild_nav(ui);
            }
            Err(e) => self.problem(ui, format!("Plex playlists: {e}")),
        }
    }

    pub(super) fn plex_download(&mut self, ui: &mut Ui) {
        let (corpus, ids) = self.scoped(ui);
        let (Some(c), Some(w)) = (self.corpora.get(corpus), self.waker.clone()) else {
            return;
        };
        let Some(p) = c.plex.as_ref() else {
            return self.say(ui, "Only Plex tracks can be saved for offline listening.");
        };
        let Ok(cache) = DownloadCache::open(self.cfg.download_limit_bytes()) else {
            return self.problem(ui, "Cannot open the download folder.");
        };
        let session = p.session.clone();
        let lib = c.lib.clone();
        let _ = w.spawn_job("plex-download", move || {
            let (mut done, mut failed) = (0, 0);
            let mut batch: Vec<std::path::PathBuf> = Vec::new();
            for id in ids {
                let Some(t) = lib.track(TrackId(id)) else {
                    continue;
                };
                let key = t.text(t.rec.remote);
                let dest = cache.path_for(session.machine_id(), key, t.rec.format.name());
                let url = session.url(t.location(), &[]);
                match session.fetch_file(&url, &dest, DOWNLOAD_MAX) {
                    Ok(()) => {
                        done += 1;
                        batch.push(dest);
                    }
                    Err(_) => failed += 1,
                }
            }
            cache.evict(&batch);
            PlexDownloaded {
                done,
                failed,
                used: cache.used(),
            }
        });
        self.say(ui, "Downloading for offline listening.");
    }

    pub(super) fn rate_on_server(
        &mut self,
        session: Option<Session>,
        keys: Vec<String>,
        tenths: u32,
    ) {
        let (Some(session), Some(w)) = (session, self.waker.clone()) else {
            return;
        };
        let _ = w.spawn_job("plex-rate", move || {
            let rating = rating_of(tenths);
            let failed = keys
                .iter()
                .filter(|k| session.rate(&RatingKey((*k).clone()), rating).is_err())
                .count();
            Said(if failed == 0 {
                Ok(String::new())
            } else {
                Err(format!(
                    "{} could not be rated on the server.",
                    count(failed, "track", "tracks")
                ))
            })
        });
    }

    pub(super) fn scrobble_on_server(&mut self, item: &QueueItem) {
        let Origin::Plex { key, .. } = &item.origin else {
            return;
        };
        let (Some(session), Some(w)) = (self.session_of(item.corpus), self.waker.clone()) else {
            return;
        };
        let key = key.clone();
        let _ = w.spawn_job("plex-scrobble", move || {
            Said(
                session
                    .scrobble(&key, true)
                    .map(|()| String::new())
                    .map_err(|e| e.to_string()),
            )
        });
    }

    pub(super) fn report(&mut self, ui: &mut Ui, force: bool) {
        let _ = (ui, force);
        if !self.cfg.plex.report_progress {
            return;
        }
        let Some(item) = self.current_item().cloned() else {
            return;
        };
        let Origin::Plex { key, .. } = &item.origin else {
            return;
        };
        let (Some(session), Some(w)) = (self.session_of(item.corpus), self.waker.clone()) else {
            return;
        };
        let state = if self.props.idle {
            PlayState::Stopped
        } else if self.props.pause {
            PlayState::Paused
        } else {
            PlayState::Playing
        };
        let (key, sid) = (key.clone(), self.session_id.clone());
        let (time_ms, duration_ms) = (
            (self.props.pos * 1000.0) as u64,
            u64::from(item.secs) * 1000,
        );
        let _ = w.spawn_job("plex-timeline", move || {
            Said(
                session
                    .timeline(&Timeline {
                        key: &key,
                        state,
                        time_ms,
                        duration_ms,
                        queue_item: None,
                        session: &sid,
                    })
                    .map(|()| String::new())
                    .map_err(|e| e.to_string()),
            )
        });
    }

    pub(super) fn deliver_plex(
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
        let msg = take!(msg, PlexToken, on_token);
        let msg = take!(msg, PlexServers, on_servers);
        let msg = take!(msg, PlexConnected, on_connected);
        let msg = take!(msg, PlexCached, on_cached);
        let msg = take!(msg, PlexFetched, on_fetched);
        let msg = take!(msg, PlexQueue, on_queue);
        let msg = take!(msg, PlexSimilar, on_similar);
        let msg = take!(msg, PlexPlaylistItems, on_playlist_items);
        let msg = take!(msg, PlexPlaylists, on_playlists);
        let msg = take!(msg, PlexDownloaded, on_downloaded);
        let msg = take!(msg, crate::msg::FilesChanged, files_changed);
        Some(msg)
    }

    fn on_token(&mut self, ui: &mut Ui, t: PlexToken) {
        match t.0 {
            Ok(Some(token)) => {
                if self.account.is_none() {
                    self.account = Some(token);
                    self.plex_refresh(ui);
                }
            }
            Ok(None) => {}
            Err(e) => self.problem(ui, format!("Cannot read the Plex sign-in: {e}")),
        }
    }

    fn on_downloaded(&mut self, ui: &mut Ui, d: PlexDownloaded) {
        let used = rot_core::fmt::bytes(d.used);
        self.say(
            ui,
            format!(
                "Downloaded {}, {} failed. Offline cache uses {used}.",
                count(d.done, "track", "tracks"),
                d.failed
            ),
        );
    }
}
