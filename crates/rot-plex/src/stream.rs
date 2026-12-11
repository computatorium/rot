use crate::model::{MediaKind, Metadata, RatingKey, Stream, StreamKind};
use crate::server::Session;
use rot_sys::secret::Secret;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Original,
    Capped(u32),
}

pub const AUDIO_QUALITIES: [(Quality, &str); 7] = [
    (Quality::Original, "Original (direct play)"),
    (Quality::Capped(320), "320 kbps"),
    (Quality::Capped(256), "256 kbps"),
    (Quality::Capped(192), "192 kbps"),
    (Quality::Capped(128), "128 kbps"),
    (Quality::Capped(96), "96 kbps"),
    (Quality::Capped(64), "64 kbps"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoQuality {
    pub id: &'static str,
    pub label: &'static str,
    pub kbps: Option<u32>,
    pub height: u32,
}

const ORIGINAL: VideoQuality = VideoQuality {
    id: "original",
    label: "Original (direct play)",
    kbps: None,
    height: 0,
};

pub const VIDEO_QUALITIES: [VideoQuality; 7] = [
    ORIGINAL,
    VideoQuality {
        id: "2160p",
        label: "4K, 40 Mbps",
        kbps: Some(40_000),
        height: 2160,
    },
    VideoQuality {
        id: "1080p20",
        label: "1080p, 20 Mbps",
        kbps: Some(20_000),
        height: 1080,
    },
    VideoQuality {
        id: "1080p10",
        label: "1080p, 10 Mbps",
        kbps: Some(10_000),
        height: 1080,
    },
    VideoQuality {
        id: "720p",
        label: "720p, 4 Mbps",
        kbps: Some(4_000),
        height: 720,
    },
    VideoQuality {
        id: "480p",
        label: "480p, 1.5 Mbps",
        kbps: Some(1_500),
        height: 480,
    },
    VideoQuality {
        id: "320p",
        label: "320p, 0.7 Mbps",
        kbps: Some(700),
        height: 320,
    },
];

pub fn video_quality(id: &str) -> VideoQuality {
    VIDEO_QUALITIES
        .iter()
        .find(|q| q.id == id)
        .copied()
        .unwrap_or(ORIGINAL)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Direct,
    Transcode,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub audio: Option<u64>,
    pub subtitle: Option<u64>,
    pub offset_ms: u64,
}

pub struct Plan {
    pub url: String,
    pub headers: Vec<(String, Secret)>,
    pub delivery: Delivery,
    pub gain_db: Option<f64>,
    pub external_subtitle: Option<String>,
}

const TARGET_LUFS: f64 = -18.0;
const GAIN_LIMIT_DB: f64 = 12.0;

pub fn loudness_gain(stream: &Stream, album: bool) -> Option<f64> {
    let direct = if album {
        stream.album_gain.or(stream.gain)
    } else {
        stream.gain
    };
    direct
        .or_else(|| stream.loudness.map(|l| TARGET_LUFS - l))
        .map(|g| g.clamp(-GAIN_LIMIT_DB, GAIN_LIMIT_DB))
}

pub fn track_gain(track: &Metadata, album: bool) -> Option<f64> {
    let (_, part) = track.first_part()?;
    part.streams
        .iter()
        .find(|s| s.kind() == Some(StreamKind::Audio))
        .and_then(|s| loudness_gain(s, album))
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioPart {
    pub key: RatingKey,
    pub part_key: String,
    pub gain_db: Option<f64>,
}

impl AudioPart {
    pub fn of(track: &Metadata, album_gain: bool) -> Option<AudioPart> {
        let (_, part) = track.first_part()?;
        Some(AudioPart {
            key: track.rating_key.clone(),
            part_key: part.key.clone(),
            gain_db: track_gain(track, album_gain),
        })
    }
}

fn identity_query(session: &Session) -> Vec<(&'static str, String)> {
    session.client().identity()
}

impl Session {
    pub fn plan_audio(&self, track: &AudioPart, quality: Quality) -> Plan {
        let gain_db = track.gain_db;
        if quality == Quality::Original {
            return Plan {
                url: self.url(&track.part_key, &[]),
                headers: self.headers(),
                delivery: Delivery::Direct,
                gain_db,
                external_subtitle: None,
            };
        }
        let kbps = match quality {
            Quality::Capped(k) => k,
            Quality::Original => 320,
        };
        let mut q = identity_query(self);
        q.retain(|(k, _)| *k != "Accept");
        let mut query: Vec<(&str, String)> = vec![
            ("path", track.key.path()),
            ("mediaIndex", "0".to_owned()),
            ("partIndex", "0".to_owned()),
            ("protocol", "hls".to_owned()),
            ("fastSeek", "1".to_owned()),
            ("directPlay", "0".to_owned()),
            ("directStream", "0".to_owned()),
            ("session", format!("{}-{}", self.client().id(), track.key)),
            ("maxAudioBitrate", kbps.to_string()),
            (
                "X-Plex-Client-Profile-Extra",
                format!(
                    "add-transcode-target(type=musicProfile&context=streaming&protocol=hls&container=mpegts&audioCodec=mp3)+add-limitation(scope=musicTranscodeTarget&scopeName=mp3&type=upperBound&name=audio.bitrate&value={kbps})"
                ),
            ),
        ];
        query.extend(q);
        Plan {
            url: self.url("/music/:/transcode/universal/start.m3u8", &query),
            headers: self.headers(),
            delivery: Delivery::Transcode,
            gain_db,
            external_subtitle: None,
        }
    }

    pub fn plan_video(
        &self,
        item: &Metadata,
        quality: VideoQuality,
        choice: &Choice,
        session_id: &str,
    ) -> Option<Plan> {
        if item.kind.is_audio() {
            return None;
        }
        let (_, part) = item.first_part()?;
        let external = choice
            .subtitle
            .and_then(|id| part.streams.iter().find(|s| s.id == id))
            .filter(|s| s.external())
            .map(|s| self.url(&s.key, &[]));
        if quality.kbps.is_none() {
            return Some(Plan {
                url: self.url(&part.key, &[]),
                headers: self.headers(),
                delivery: Delivery::Direct,
                gain_db: None,
                external_subtitle: external,
            });
        }
        let mut query: Vec<(&str, String)> = vec![
            ("path", item.rating_key.path()),
            ("mediaIndex", "0".to_owned()),
            ("partIndex", "0".to_owned()),
            ("protocol", "hls".to_owned()),
            ("fastSeek", "1".to_owned()),
            ("directPlay", "0".to_owned()),
            ("directStream", "1".to_owned()),
            ("copyts", "1".to_owned()),
            ("session", session_id.to_owned()),
            ("offset", (choice.offset_ms / 1000).to_string()),
            (
                "videoResolution",
                format!("{}x{}", quality.height * 16 / 9, quality.height),
            ),
            (
                "maxVideoBitrate",
                quality.kbps.unwrap_or_default().to_string(),
            ),
            (
                "subtitles",
                if choice.subtitle.is_some() && external.is_none() {
                    "burn"
                } else {
                    "auto"
                }
                .to_owned(),
            ),
        ];
        let mut q = identity_query(self);
        q.retain(|(k, _)| *k != "Accept");
        for (k, v) in &mut q {
            if *k == "X-Plex-Platform" {
                *v = "Chrome".to_owned();
            }
        }
        query.extend(q);
        Some(Plan {
            url: self.url("/video/:/transcode/universal/start.m3u8", &query),
            headers: self.headers(),
            delivery: Delivery::Transcode,
            gain_db: None,
            external_subtitle: external,
        })
    }

    pub fn download_url(&self, track: &Metadata) -> Option<String> {
        let (_, part) = track.first_part()?;
        (track.kind == MediaKind::Track).then(|| self.url(&part.key, &[]))
    }
}
