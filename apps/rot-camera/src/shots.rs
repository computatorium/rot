use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rot_capture::deliver::{self, Brand, Delivered, Out, Pixels, Target};
use rot_capture::encode::{self, Plan, Volume};
use rot_ui::Image;

use crate::camera::Look;
use crate::config::{Shot, Video};
use crate::filters::{self, Ctx, Glyphs, Raster};

pub const BRAND: Brand = Brand {
    name: "Camera",
    software: "Rot Camera",
    stem: "camera",
};

pub const STRIP_LEN: usize = 24;
pub const STRIP_THUMB: u32 = 160;
const MIC_VOLUME: f64 = 1.0;

pub fn develop(still: &Raster, look: &Look, glyphs: &dyn Glyphs) -> Raster {
    match look.filter {
        Some(f) => {
            let ctx = Ctx {
                seed: 1,
                glyphs: Some(glyphs),
            };
            filters::render(f, look.strength, still, &ctx)
        }
        None => still.clone(),
    }
}

pub fn burst(
    stills: &[std::sync::Arc<Raster>],
    look: &Look,
    glyphs: &dyn Glyphs,
) -> Result<Raster> {
    let tiles: Vec<Raster> = stills
        .iter()
        .map(|s| develop(&s.fit(s.w / 2), look, glyphs))
        .collect();
    Raster::sheet(&tiles).context("the burst has no pictures")
}

pub fn folder(shot: &Shot) -> Target {
    Target::Folder {
        dir: shot.dir(),
        pattern: shot.filename.clone(),
    }
}

pub fn save(developed: Raster, shot: &Shot, target: Target) -> Result<Delivered> {
    deliver::deliver(
        &Pixels {
            width: developed.w as u32,
            height: developed.h as u32,
            rgba: developed.px,
        },
        &Out {
            brand: BRAND,
            format: shot.format,
            quality: shot.quality.clamp(1, 100),
            target,
            copy: false,
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Photo,
    Video,
}

const VIDEO_EXTENSIONS: [&str; 4] = ["mp4", "mkv", "webm", "mov"];

fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    if VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        Some(Kind::Video)
    } else if rot_codec::supported_extension(&ext) {
        Some(Kind::Photo)
    } else {
        None
    }
}

pub fn recent(photos: &Path, videos: &Path) -> Vec<(PathBuf, Kind)> {
    let mut files: Vec<(std::time::SystemTime, PathBuf, Kind)> = [photos, videos]
        .into_iter()
        .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten())
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let path = e.path();
            let kind = kind_of(&path)?;
            let empty = kind == Kind::Video && e.metadata().ok()?.len() == 0;
            (!empty).then_some((e.metadata().ok()?.modified().ok()?, path, kind))
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.dedup_by(|a, b| a.1 == b.1);
    files
        .into_iter()
        .take(STRIP_LEN)
        .map(|(_, p, k)| (p, k))
        .collect()
}

pub fn thumbnail(path: &Path) -> Option<Image> {
    let f = rot_codec::thumbnail(path, STRIP_THUMB).ok()?;
    Image::from_rgba(f.w, f.h, f.rgba).ok()
}

pub fn video_plan(video: &Video, fps: u32) -> Result<Plan> {
    let (codec, audio) = video.codecs();
    let plan = Plan {
        clip: None,
        container: video.container,
        video: codec,
        audio,
        quality: video.quality,
        fps: fps.clamp(1, 60),
        hws: encode::candidates(rot_capture::media::Encoder::Auto, video.container, codec)?,
        system: None,
        microphone: video.microphone.then_some(Volume(MIC_VOLUME)),
    };
    plan.check()?;
    Ok(plan)
}

pub fn clip_name(video: &Video) -> Result<PathBuf> {
    deliver::reserve(
        &video.dir(),
        &deliver::stamp(&video.filename, BRAND),
        video.container.ext(),
    )
}
