use std::path::Path;

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::Accessor;
use rot_core::fmt::{self, clock};

use rot_playback::player::{Lists, TrackKind};

pub struct Live<'a> {
    pub duration: f64,
    pub lists: &'a Lists,
}

pub fn lines(path: &Path, live: Option<Live<'_>>) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |label: &str, value: String| {
        if !value.is_empty() {
            out.push(format!("{label}: {value}"));
        }
    };
    let tagged = lofty::read_from_path(path).ok();
    if let Some(t) = &tagged {
        let tag = t.primary_tag().or_else(|| t.first_tag());
        let text = |f: fn(&lofty::tag::Tag) -> Option<std::borrow::Cow<'_, str>>| {
            tag.and_then(f)
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        add("Title", text(|t| t.title()));
        add("Artist", text(|t| t.artist()));
        add("Album", text(|t| t.album()));
        add("Genre", text(|t| t.genre()));
        add(
            "Track",
            tag.and_then(|t| t.track())
                .map(|n| n.to_string())
                .unwrap_or_default(),
        );
        add(
            "Year",
            tag.and_then(|t| t.year())
                .map(|n| n.to_string())
                .unwrap_or_default(),
        );
    }
    let secs = tagged
        .as_ref()
        .map(|t| t.properties().duration().as_secs_f64())
        .filter(|s| *s > 0.0)
        .or(live.as_ref().map(|l| l.duration).filter(|s| *s > 0.0));
    add("Duration", secs.map(clock).unwrap_or_default());
    let codecs: Vec<String> = live.as_ref().map_or_else(Vec::new, |l| {
        [TrackKind::Video, TrackKind::Audio]
            .into_iter()
            .flat_map(|k| l.lists.tracks_of(k))
            .filter(|t| !t.codec.is_empty())
            .map(|t| t.codec.clone())
            .collect()
    });
    let codec = if codecs.is_empty() {
        tagged
            .as_ref()
            .map(|t| format!("{:?}", t.file_type()).to_uppercase())
            .unwrap_or_default()
    } else {
        codecs.join(", ")
    };
    add("Codec", codec);
    if let Some(t) = &tagged {
        let p = t.properties();
        add(
            "Bitrate",
            p.audio_bitrate()
                .map(|b| format!("{b} kbit/s"))
                .unwrap_or_default(),
        );
        add(
            "Sample rate",
            p.sample_rate()
                .map(|r| format!("{r} Hz"))
                .unwrap_or_default(),
        );
        add(
            "Channels",
            p.channels().map(|c| c.to_string()).unwrap_or_default(),
        );
    }
    add(
        "File size",
        std::fs::metadata(path)
            .map(|m| fmt::bytes(m.len()))
            .unwrap_or_default(),
    );
    add("Path", path.display().to_string());
    out
}
