use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rot_desktop::abus::{self, supervise_bus};
use rot_ui::Waker;
use zbus::Connection;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

const NAME_PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const POLL: Duration = Duration::from_millis(400);
const SEEK_JUMP_US: i64 = 3_000_000;

#[derive(Clone, Copy, Debug)]
pub struct Identity {
    pub bus_name: &'static str,
    pub program: &'static str,
    pub identity: &'static str,
    pub desktop_entry: &'static str,
    pub track_path: &'static str,
    pub mime_types: &'static [&'static str],
    pub rate_control: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub status: &'static str,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: String,
    pub length_us: i64,
    pub position_us: i64,
    pub volume: f64,
    pub rate: f64,
    pub shuffle: bool,
    pub loop_status: &'static str,
    pub can_next: bool,
    pub can_prev: bool,
    pub loaded: bool,
    pub track_id: u64,
    pub can_seek: bool,
}

pub type Shared = Arc<Mutex<Snapshot>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    SeekBy(i64),
    SeekTo(i64),
    Volume(f64),
    Rate(f64),
    Shuffle(bool),
    Loop(String),
    Open(String),
    Quit,
}

fn read(s: &Shared) -> Snapshot {
    s.lock().map(|g| g.clone()).unwrap_or_default()
}

struct Root {
    waker: Waker,
    id: Identity,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {}

    fn quit(&self) {
        self.waker.send(Control::Quit);
    }

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &str {
        self.id.identity
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        self.id.desktop_entry
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<&'static str> {
        vec!["file", "http", "https"]
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<&'static str> {
        self.id.mime_types.to_vec()
    }
}

struct Player {
    state: Shared,
    waker: Waker,
    id: Identity,
}

fn value(v: impl Into<Value<'static>>) -> Option<OwnedValue> {
    OwnedValue::try_from(v.into()).ok()
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {
        self.waker.send(Control::Next);
    }

    fn previous(&self) {
        self.waker.send(Control::Previous);
    }

    fn pause(&self) {
        self.waker.send(Control::Pause);
    }

    fn play_pause(&self) {
        self.waker.send(Control::PlayPause);
    }

    fn stop(&self) {
        self.waker.send(Control::Stop);
    }

    fn play(&self) {
        self.waker.send(Control::Play);
    }

    fn seek(&self, offset: i64) {
        self.waker.send(Control::SeekBy(offset));
    }

    fn set_position(&self, track: ObjectPath<'_>, position: i64) {
        let current = format!("{}/{}", self.id.track_path, read(&self.state).track_id);
        if track.as_str() == current {
            self.waker.send(Control::SeekTo(position));
        }
    }

    fn open_uri(&self, uri: String) {
        self.waker.send(Control::Open(uri));
    }

    #[zbus(signal)]
    async fn seeked(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        position: i64,
    ) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> String {
        let s = read(&self.state);
        if s.status.is_empty() {
            "Stopped"
        } else {
            s.status
        }
        .to_string()
    }

    #[zbus(property)]
    fn loop_status(&self) -> String {
        let s = read(&self.state);
        if s.loop_status.is_empty() {
            "None"
        } else {
            s.loop_status
        }
        .to_string()
    }

    #[zbus(property)]
    fn set_loop_status(&self, v: String) {
        self.waker.send(Control::Loop(v));
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        let r = read(&self.state).rate;
        if r > 0.0 { r } else { 1.0 }
    }

    #[zbus(property)]
    fn set_rate(&self, v: f64) {
        if self.id.rate_control {
            self.waker.send(Control::Rate(v));
        }
    }

    #[zbus(property)]
    fn shuffle(&self) -> bool {
        read(&self.state).shuffle
    }

    #[zbus(property)]
    fn set_shuffle(&self, v: bool) {
        self.waker.send(Control::Shuffle(v));
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let s = read(&self.state);
        let mut m = HashMap::new();
        let id = ObjectPath::try_from(format!("{}/{}", self.id.track_path, s.track_id)).ok();
        if let Some(v) = id.and_then(|p| value(p.to_owned())) {
            m.insert("mpris:trackid".to_string(), v);
        }
        if !s.loaded {
            return m;
        }
        let mut put = |k: &str, v: Option<OwnedValue>| {
            if let Some(v) = v {
                m.insert(k.to_string(), v);
            }
        };
        put("mpris:length", value(s.length_us));
        put("xesam:title", value(s.title.clone()));
        if !s.artist.is_empty() {
            put("xesam:artist", value(vec![s.artist.clone()]));
        }
        if !s.album.is_empty() {
            put("xesam:album", value(s.album.clone()));
        }
        if !s.art_url.is_empty() {
            put("mpris:artUrl", value(s.art_url.clone()));
        }
        m
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        read(&self.state).volume
    }

    #[zbus(property)]
    fn set_volume(&self, v: f64) {
        self.waker.send(Control::Volume(v));
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        read(&self.state).position_us
    }

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        if self.id.rate_control { 0.25 } else { 1.0 }
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        if self.id.rate_control { 4.0 } else { 1.0 }
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        read(&self.state).can_next
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        read(&self.state).can_prev
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        read(&self.state).can_seek
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}

pub fn spawn(id: Identity, waker: Waker, state: Shared) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("mpris".into())
        .spawn(move || {
            async_io::block_on(supervise_bus(
                id.program,
                "session bus",
                false,
                {
                    let (w, s) = (waker.clone(), state.clone());
                    move |b| {
                        b.serve_at(
                            PATH,
                            Root {
                                waker: w.clone(),
                                id,
                            },
                        )?
                        .serve_at(
                            PATH,
                            Player {
                                state: s.clone(),
                                waker: w.clone(),
                                id,
                            },
                        )
                    }
                },
                |_| true,
                {
                    let state = state.clone();
                    move |conn| serve(id, conn, state.clone())
                },
            ));
        })
        .map(|_| ())
}

async fn serve(id: Identity, conn: Connection, state: Shared) -> Result<(), String> {
    let name = format!("{NAME_PREFIX}{}", id.bus_name);
    let e = |e: zbus::Error| format!("{name}: {e}");
    let flags = zbus::fdo::RequestNameFlags::DoNotQueue;
    conn.request_name_with_flags(name.as_str(), flags.into())
        .await
        .map_err(e)?;
    let iface = conn
        .object_server()
        .interface::<_, Player>(PATH)
        .await
        .map_err(e)?;
    let mut last = read(&state);
    loop {
        abus::sleep(POLL).await;
        let now = read(&state);
        if now == last {
            continue;
        }
        let guard = iface.get().await;
        let em = iface.signal_emitter();
        if now.status != last.status {
            guard.playback_status_changed(em).await.map_err(e)?;
        }
        if (
            &now.title,
            &now.artist,
            &now.album,
            &now.art_url,
            now.length_us,
            now.loaded,
        ) != (
            &last.title,
            &last.artist,
            &last.album,
            &last.art_url,
            last.length_us,
            last.loaded,
        ) {
            guard.metadata_changed(em).await.map_err(e)?;
        }
        if now.volume != last.volume {
            guard.volume_changed(em).await.map_err(e)?;
        }
        if now.rate != last.rate {
            guard.rate_changed(em).await.map_err(e)?;
        }
        if now.shuffle != last.shuffle {
            guard.shuffle_changed(em).await.map_err(e)?;
        }
        if now.loop_status != last.loop_status {
            guard.loop_status_changed(em).await.map_err(e)?;
        }
        if now.can_next != last.can_next {
            guard.can_go_next_changed(em).await.map_err(e)?;
        }
        if now.can_prev != last.can_prev {
            guard.can_go_previous_changed(em).await.map_err(e)?;
        }
        if (now.position_us - last.position_us).abs() > SEEK_JUMP_US && now.status == last.status {
            Player::seeked(em, now.position_us).await.map_err(e)?;
        }
        last = now;
    }
}
