use std::path::Path;

use rot_core::uri::percent_encode;
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;

use crate::client::Client;
use crate::discovery::{Connection, Server};
use crate::error::PlexError;
use crate::error::Result;
use crate::http::{self, IMAGE_MAX, Method, Request};
use crate::model::{
    Container, Envelope, Library, LibraryKind, MediaKind, Metadata, Page, PlayState, Rating,
    RatingKey, Station,
};

pub const PAGE: u32 = 500;
const IDENTIFIER: &str = "com.plexapp.plugins.library";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Title,
    Added,
    Played,
    Year,
    Rating,
}

impl Sort {
    fn field(self) -> &'static str {
        match self {
            Sort::Title => "titleSort",
            Sort::Added => "addedAt",
            Sort::Played => "lastViewedAt",
            Sort::Year => "year",
            Sort::Rating => "userRating",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Timeline<'a> {
    pub key: &'a RatingKey,
    pub state: PlayState,
    pub time_ms: u64,
    pub duration_ms: u64,
    pub queue_item: Option<u64>,
    pub session: &'a str,
}

#[derive(Clone, Debug)]
pub struct PlayQueue {
    pub id: u64,
    pub selected: Option<u64>,
    pub items: Vec<Metadata>,
}

#[derive(Clone)]
pub struct Session {
    client: Client,
    name: String,
    machine_id: String,
    base: String,
    token: Secret,
    cancel: CancelToken,
}

type Query<'a> = &'a [(&'a str, String)];

fn encode(query: Query<'_>) -> String {
    query
        .iter()
        .map(|(k, v)| format!("{k}={}", percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

impl Session {
    pub fn new(
        client: Client,
        server: &Server,
        connection: &Connection,
        cancel: CancelToken,
    ) -> Session {
        Session {
            client,
            name: server.name.clone(),
            machine_id: server.machine_id.clone(),
            base: connection.uri.clone(),
            token: Secret::new(server.token.expose().to_owned()),
            cancel,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn machine_id(&self) -> &str {
        &self.machine_id
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    pub fn url(&self, path: &str, query: Query<'_>) -> String {
        let q = encode(query);
        let sep = if path.contains('?') { '&' } else { '?' };
        if q.is_empty() {
            format!("{}{path}", self.base)
        } else {
            format!("{}{path}{sep}{q}", self.base)
        }
    }

    pub fn headers(&self) -> Vec<(String, Secret)> {
        self.client.headers(Some(&self.token))
    }

    fn container(
        &self,
        method: Method,
        path: &str,
        query: Query<'_>,
        what: &'static str,
    ) -> Result<Container> {
        let url = self.url(path, query);
        let headers = self.headers();
        let env: Envelope = http::json(&Request::new(method, &url, &headers, &self.cancel), what)?;
        Ok(env.container)
    }

    fn fire(&self, method: Method, path: &str, query: Query<'_>, what: &'static str) -> Result<()> {
        let url = self.url(path, query);
        let headers = self.headers();
        http::send_request(&Request::new(method, &url, &headers, &self.cancel), what)
    }

    pub fn libraries(&self) -> Result<Vec<Library>> {
        let c = self.container(Method::Get, "/library/sections", &[], "listing libraries")?;
        Ok(c.directories
            .into_iter()
            .map(|d| Library {
                key: d.key,
                kind: LibraryKind::from_type(&d.kind),
                title: d.title,
            })
            .collect())
    }

    fn paged(
        &self,
        path: &str,
        query: &mut Vec<(&str, String)>,
        start: u32,
        size: u32,
        what: &'static str,
    ) -> Result<Page> {
        query.push(("X-Plex-Container-Start", start.to_string()));
        query.push(("X-Plex-Container-Size", size.min(PAGE).to_string()));
        let c = self.container(Method::Get, path, query, what)?;
        Ok(Page {
            total: c.total_size.unwrap_or(c.size),
            start,
            items: c.metadata,
        })
    }

    pub fn items(
        &self,
        library: &Library,
        kind: MediaKind,
        sort: Sort,
        start: u32,
    ) -> Result<Page> {
        let mut q: Vec<(&str, String)> = Vec::new();
        if let Some(t) = kind.type_id() {
            q.push(("type", t.to_string()));
        }
        q.push(("sort", format!("{}:asc", sort.field())));
        self.paged(
            &format!("/library/sections/{}/all", library.key),
            &mut q,
            start,
            PAGE,
            "listing a library",
        )
    }

    pub fn search(
        &self,
        library: &Library,
        kind: MediaKind,
        text: &str,
        start: u32,
    ) -> Result<Page> {
        let mut q: Vec<(&str, String)> = vec![("query", text.to_owned())];
        if let Some(t) = kind.type_id() {
            q.push(("type", t.to_string()));
        }
        self.paged(
            &format!("/library/sections/{}/search", library.key),
            &mut q,
            start,
            PAGE,
            "searching",
        )
    }

    pub fn children(&self, key: &RatingKey, start: u32) -> Result<Page> {
        self.paged(
            &format!("{}/children", key.path()),
            &mut Vec::new(),
            start,
            PAGE,
            "listing children",
        )
    }

    pub fn metadata(&self, key: &RatingKey) -> Result<Option<Metadata>> {
        let c = self.container(Method::Get, &key.path(), &[], "reading details")?;
        Ok(c.metadata.into_iter().next())
    }

    pub fn on_deck(&self) -> Result<Vec<Metadata>> {
        let c = self.container(Method::Get, "/library/onDeck", &[], "reading on deck")?;
        Ok(c.metadata)
    }

    pub fn continue_watching(&self) -> Result<Vec<Metadata>> {
        let c = self.container(
            Method::Get,
            "/hubs/continueWatching/items",
            &[],
            "reading continue watching",
        )?;
        Ok(c.hubs
            .into_iter()
            .flat_map(|h| h.metadata)
            .chain(c.metadata)
            .collect())
    }

    pub fn recently_added(&self, library: &Library, kind: MediaKind) -> Result<Vec<Metadata>> {
        let mut q: Vec<(&str, String)> = Vec::new();
        if let Some(t) = kind.type_id() {
            q.push(("type", t.to_string()));
        }
        let page = self.paged(
            &format!("/library/sections/{}/recentlyAdded", library.key),
            &mut q,
            0,
            50,
            "reading recently added",
        )?;
        Ok(page.items)
    }

    pub fn rate(&self, key: &RatingKey, rating: Option<Rating>) -> Result<()> {
        let value = rating.map_or(-1, |r| i32::from(r.raw()));
        self.fire(
            Method::Put,
            "/:/rate",
            &[
                ("key", key.to_string()),
                ("identifier", IDENTIFIER.to_owned()),
                ("rating", value.to_string()),
            ],
            "saving a rating",
        )
    }

    pub fn scrobble(&self, key: &RatingKey, watched: bool) -> Result<()> {
        self.fire(
            Method::Get,
            if watched {
                "/:/scrobble"
            } else {
                "/:/unscrobble"
            },
            &[
                ("key", key.to_string()),
                ("identifier", IDENTIFIER.to_owned()),
            ],
            "saving the watched state",
        )
    }

    pub fn timeline(&self, t: &Timeline<'_>) -> Result<()> {
        let mut q: Vec<(&str, String)> = vec![
            ("ratingKey", t.key.to_string()),
            ("key", t.key.path()),
            ("identifier", IDENTIFIER.to_owned()),
            ("state", t.state.word().to_owned()),
            ("time", t.time_ms.to_string()),
            ("duration", t.duration_ms.to_string()),
            ("X-Plex-Session-Identifier", t.session.to_owned()),
        ];
        if let Some(item) = t.queue_item {
            q.push(("playQueueItemID", item.to_string()));
        }
        self.fire(Method::Get, "/:/timeline", &q, "reporting progress")
    }

    fn server_uri(&self, path: &str) -> String {
        format!("server://{}/{IDENTIFIER}{path}", self.machine_id)
    }

    fn queue(&self, c: Container) -> PlayQueue {
        PlayQueue {
            id: c.play_queue_id.unwrap_or(0),
            selected: c.play_queue_selected_item_id,
            items: c.metadata,
        }
    }

    pub fn play_queue(
        &self,
        kind: MediaKind,
        key: &RatingKey,
        shuffle: bool,
        continuous: bool,
    ) -> Result<PlayQueue> {
        let kind_name = if kind.is_audio() { "audio" } else { "video" };
        let c = self.container(
            Method::Post,
            "/playQueues",
            &[
                ("type", kind_name.to_owned()),
                ("uri", self.server_uri(&key.path())),
                ("shuffle", u8::from(shuffle).to_string()),
                ("continuous", u8::from(continuous).to_string()),
                ("repeat", "0".to_owned()),
            ],
            "creating a play queue",
        )?;
        Ok(self.queue(c))
    }

    pub fn stations(&self, seed: &RatingKey) -> Result<Vec<Station>> {
        let c = self.container(
            Method::Get,
            &seed.path(),
            &[("includeStations", "1".to_owned())],
            "listing radio stations",
        )?;
        Ok(c.metadata.into_iter().flat_map(|m| m.stations).collect())
    }

    pub fn radio(&self, seed: &RatingKey) -> Result<PlayQueue> {
        let stations = self.stations(seed)?;
        let station = stations
            .iter()
            .find(|s| s.title.to_lowercase().contains("radio"))
            .or_else(|| stations.first())
            .ok_or(PlexError::NotFound)?;
        let c = self.container(
            Method::Post,
            "/playQueues",
            &[
                ("type", "audio".to_owned()),
                ("uri", self.server_uri(&station.key)),
                ("repeat", "0".to_owned()),
            ],
            "creating a radio queue",
        )?;
        Ok(self.queue(c))
    }

    pub fn select_streams(
        &self,
        part: u64,
        audio: Option<u64>,
        subtitle: Option<u64>,
    ) -> Result<()> {
        let mut q: Vec<(&str, String)> = Vec::new();
        if let Some(a) = audio {
            q.push(("audioStreamID", a.to_string()));
        }
        if let Some(s) = subtitle {
            q.push(("subtitleStreamID", s.to_string()));
        }
        if q.is_empty() {
            return Ok(());
        }
        self.fire(
            Method::Put,
            &format!("/library/parts/{part}"),
            &q,
            "choosing streams",
        )
    }

    pub fn similar(&self, key: &RatingKey, limit: u32) -> Result<Vec<Metadata>> {
        let c = self.container(
            Method::Get,
            &format!("{}/nearest", key.path()),
            &[
                ("limit", limit.to_string()),
                ("maxDistance", "0.25".to_owned()),
            ],
            "finding similar tracks",
        )?;
        Ok(c.metadata)
    }

    pub fn playlists(&self, audio: bool) -> Result<Vec<Metadata>> {
        let c = self.container(
            Method::Get,
            "/playlists",
            &[(
                "playlistType",
                if audio { "audio" } else { "video" }.to_owned(),
            )],
            "listing playlists",
        )?;
        Ok(c.metadata)
    }

    pub fn playlist_items(&self, playlist: &RatingKey, start: u32) -> Result<Page> {
        self.paged(
            &format!("/playlists/{playlist}/items"),
            &mut Vec::new(),
            start,
            PAGE,
            "reading a playlist",
        )
    }

    pub fn create_playlist(&self, title: &str, audio: bool, first: &RatingKey) -> Result<Metadata> {
        let c = self.container(
            Method::Post,
            "/playlists",
            &[
                ("type", if audio { "audio" } else { "video" }.to_owned()),
                ("title", title.to_owned()),
                ("smart", "0".to_owned()),
                ("uri", self.server_uri(&first.path())),
            ],
            "creating a playlist",
        )?;
        Ok(c.metadata.into_iter().next().unwrap_or_default())
    }

    pub fn add_to_playlist(&self, playlist: &RatingKey, items: &[RatingKey]) -> Result<()> {
        let ids = items
            .iter()
            .map(RatingKey::as_str)
            .collect::<Vec<_>>()
            .join(",");
        self.fire(
            Method::Put,
            &format!("/playlists/{playlist}/items"),
            &[("uri", self.server_uri(&format!("/library/metadata/{ids}")))],
            "adding to a playlist",
        )
    }

    pub fn remove_from_playlist(&self, playlist: &RatingKey, item: u64) -> Result<()> {
        self.fire(
            Method::Delete,
            &format!("/playlists/{playlist}/items/{item}"),
            &[],
            "removing from a playlist",
        )
    }

    pub fn delete_playlist(&self, playlist: &RatingKey) -> Result<()> {
        self.fire(
            Method::Delete,
            &format!("/playlists/{playlist}"),
            &[],
            "deleting a playlist",
        )
    }

    pub fn artwork_url(&self, path: &str, edge: u32) -> String {
        self.url(
            "/photo/:/transcode",
            &[
                ("width", edge.to_string()),
                ("height", edge.to_string()),
                ("minSize", "1".to_owned()),
                ("upscale", "0".to_owned()),
                ("url", path.to_owned()),
            ],
        )
    }

    pub fn fetch_artwork(&self, path: &str, edge: u32, dest: &Path) -> Result<()> {
        let url = self.artwork_url(path, edge);
        let headers = self.headers();
        http::download_to(
            &Request::new(Method::Get, &url, &headers, &self.cancel),
            dest,
            IMAGE_MAX,
            "fetching artwork",
        )
    }

    pub fn fetch_file(&self, url: &str, dest: &Path, max: u64) -> Result<()> {
        let headers = self.headers();
        http::download_to(
            &Request::new(Method::Get, url, &headers, &self.cancel),
            dest,
            max,
            "downloading",
        )
    }
}
