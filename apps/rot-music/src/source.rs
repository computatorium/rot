use std::path::PathBuf;

use rot_plex::{AudioPart, DownloadCache, Quality, RatingKey, Session};

use crate::library::{Art, Library, TrackId};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    Local,
    Plex { server: String, key: RatingKey },
}

#[derive(Clone, Debug)]
pub struct Playable {
    pub target: String,
    pub options: Vec<(&'static str, String)>,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub enum ArtRef {
    Folder(PathBuf),
    Embedded(PathBuf),
    Remote { path: String },
}

pub type Remote = Box<dyn FnOnce() -> Result<String, String> + Send>;

pub trait Source {
    fn playable(&self, lib: &Library, id: TrackId) -> Option<Playable>;
    fn art(&self, lib: &Library, id: TrackId) -> Option<ArtRef>;
    fn icon(&self) -> &'static str;
    fn writable(&self) -> bool;
    fn session(&self) -> Option<&Session>;
    fn rate(&self, keys: Vec<RatingKey>, tenths: u32) -> Option<Remote>;
    fn scrobble(&self, origin: &Origin) -> Option<Remote>;
}

pub struct LocalSource;

impl Source for LocalSource {
    fn playable(&self, lib: &Library, id: TrackId) -> Option<Playable> {
        let t = lib.track(id)?;
        Some(Playable {
            target: t.location().to_owned(),
            options: Vec::new(),
            origin: Origin::Local,
        })
    }

    fn art(&self, lib: &Library, id: TrackId) -> Option<ArtRef> {
        let t = lib.track(id)?;
        let file = PathBuf::from(t.location());
        match t.rec.art {
            Art::None => None,
            Art::Embedded => Some(ArtRef::Embedded(file)),
            Art::Folder => file.parent().map(|d| ArtRef::Folder(d.to_path_buf())),
        }
    }

    fn icon(&self) -> &'static str {
        "folder-music"
    }

    fn writable(&self) -> bool {
        true
    }

    fn session(&self) -> Option<&Session> {
        None
    }

    fn rate(&self, _keys: Vec<RatingKey>, _tenths: u32) -> Option<Remote> {
        None
    }

    fn scrobble(&self, _origin: &Origin) -> Option<Remote> {
        None
    }
}

pub struct PlexSource {
    pub session: Session,
    pub quality: Quality,
    pub album_gain: bool,
    pub gain_enabled: bool,
    pub cache: Option<DownloadCache>,
}

impl PlexSource {
    pub fn cache_file(&self, lib: &Library, id: TrackId) -> Option<PathBuf> {
        let t = lib.track(id)?;
        let key = t.text(t.rec.remote);
        let cache = self.cache.as_ref()?;
        let ext = t.rec.format.name();
        cache.lookup(self.session.machine_id(), key, ext)
    }
}

impl Source for PlexSource {
    fn playable(&self, lib: &Library, id: TrackId) -> Option<Playable> {
        let t = lib.track(id)?;
        let key = RatingKey(t.text(t.rec.remote).to_owned());
        let origin = Origin::Plex {
            server: self.session.machine_id().to_owned(),
            key: key.clone(),
        };
        let gain = t
            .rec
            .gain(self.album_gain)
            .map(f64::from)
            .filter(|_| self.gain_enabled);
        if let Some(file) = self.cache_file(lib, id) {
            return Some(Playable {
                target: file.to_string_lossy().into_owned(),
                options: gain_option(gain),
                origin,
            });
        }
        let plan = self.session.plan_audio(
            &AudioPart {
                key,
                part_key: t.location().to_owned(),
                gain_db: gain,
            },
            self.quality,
        );
        let mut options = gain_option(plan.gain_db.filter(|_| self.gain_enabled));
        options.push(("ytdl", "no".to_owned()));
        let headers: Vec<String> = plan
            .headers
            .iter()
            .map(|(k, v)| format!("{k}: {}", v.expose()))
            .collect();
        options.push(("http-header-fields", headers.join(",")));
        Some(Playable {
            target: plan.url,
            options,
            origin,
        })
    }

    fn art(&self, lib: &Library, id: TrackId) -> Option<ArtRef> {
        let t = lib.track(id)?;
        let p = t.text(t.rec.art_ref);
        (!p.is_empty()).then(|| ArtRef::Remote { path: p.to_owned() })
    }

    fn icon(&self) -> &'static str {
        "network-server"
    }

    fn writable(&self) -> bool {
        false
    }

    fn session(&self) -> Option<&Session> {
        Some(&self.session)
    }

    fn rate(&self, keys: Vec<RatingKey>, tenths: u32) -> Option<Remote> {
        let session = self.session.clone();
        Some(Box::new(move || {
            let rating = u8::try_from(tenths)
                .ok()
                .filter(|t| *t > 0)
                .and_then(rot_plex::model::Rating::new);
            let failed = keys
                .iter()
                .filter(|k| session.rate(k, rating).is_err())
                .count();
            if failed == 0 {
                Ok(String::new())
            } else {
                Err(format!(
                    "{} could not be rated on the server.",
                    rot_core::fmt::count(failed, "track", "tracks")
                ))
            }
        }))
    }

    fn scrobble(&self, origin: &Origin) -> Option<Remote> {
        let Origin::Plex { key, .. } = origin else {
            return None;
        };
        let (session, key) = (self.session.clone(), key.clone());
        Some(Box::new(move || {
            session
                .scrobble(&key, true)
                .map(|()| String::new())
                .map_err(|e| e.to_string())
        }))
    }
}

fn gain_option(gain: Option<f64>) -> Vec<(&'static str, String)> {
    gain.map(|g| ("replaygain-fallback", format!("{g:.2}")))
        .into_iter()
        .collect()
}
