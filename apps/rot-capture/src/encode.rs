use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::config::{AudioCodec, Container, Encoder, Quality, VideoCodec};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PlanError {
    #[error("{container} files cannot hold {codec} video; choose {fits}")]
    Video {
        container: &'static str,
        codec: &'static str,
        fits: &'static str,
    },
    #[error("{container} files cannot hold {codec} sound; choose {fits}")]
    Audio {
        container: &'static str,
        codec: &'static str,
        fits: &'static str,
    },
    #[error("the {encoder} encoder cannot make {codec} video")]
    Encoder {
        encoder: &'static str,
        codec: &'static str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hw {
    Vaapi,
    Nvenc,
    Vulkan,
    Software,
    Lossless,
}

impl Hw {
    pub fn name(self) -> &'static str {
        match self {
            Hw::Vaapi => "VA-API",
            Hw::Nvenc => "NVENC",
            Hw::Vulkan => "Vulkan Video",
            Hw::Software => "software",
            Hw::Lossless => "lossless",
        }
    }
}

impl Container {
    pub fn name(self) -> &'static str {
        match self {
            Container::Mp4 => "MP4",
            Container::Mkv => "Matroska",
            Container::Webm => "WebM",
            Container::Mov => "QuickTime",
            Container::Gif => "GIF",
            Container::Webp => "WebP",
            Container::Apng => "APNG",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Container::Mp4 => "mp4",
            Container::Mkv => "mkv",
            Container::Webm => "webm",
            Container::Mov => "mov",
            Container::Gif => "gif",
            Container::Webp => "webp",
            Container::Apng => "png",
        }
    }

    pub fn animated(self) -> bool {
        matches!(self, Container::Gif | Container::Webp | Container::Apng)
    }

    fn video_fits(self) -> (&'static [VideoCodec], &'static str) {
        match self {
            Container::Webm => (&[VideoCodec::Vp9, VideoCodec::Av1], "vp9 or av1"),
            Container::Mov => (&[VideoCodec::H264, VideoCodec::Hevc], "h264 or hevc"),
            _ => (
                &[
                    VideoCodec::H264,
                    VideoCodec::Hevc,
                    VideoCodec::Av1,
                    VideoCodec::Vp9,
                ],
                "",
            ),
        }
    }

    fn audio_fits(self) -> (&'static [AudioCodec], &'static str) {
        match self {
            Container::Webm => (&[AudioCodec::Opus], "opus"),
            Container::Mov => (&[AudioCodec::Aac], "aac"),
            _ => (&[AudioCodec::Aac, AudioCodec::Opus, AudioCodec::Flac], ""),
        }
    }
}

impl VideoCodec {
    pub fn name(self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264",
            VideoCodec::Hevc => "HEVC",
            VideoCodec::Av1 => "AV1",
            VideoCodec::Vp9 => "VP9",
        }
    }
}

impl AudioCodec {
    pub fn name(self) -> &'static str {
        match self {
            AudioCodec::Aac => "AAC",
            AudioCodec::Opus => "Opus",
            AudioCodec::Flac => "FLAC",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume(pub f64);

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub width: u32,
    pub length: Duration,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub clip: Option<Clip>,
    pub container: Container,
    pub video: VideoCodec,
    pub audio: AudioCodec,
    pub quality: Quality,
    pub fps: u32,
    pub hws: Vec<Hw>,
    pub system: Option<Volume>,
    pub microphone: Option<Volume>,
}

impl Plan {
    pub fn check(&self) -> Result<(), PlanError> {
        if self.container.animated() {
            return Ok(());
        }
        let (videos, fits) = self.container.video_fits();
        if !videos.contains(&self.video) {
            return Err(PlanError::Video {
                container: self.container.name(),
                codec: self.video.name(),
                fits,
            });
        }
        let (audios, fits) = self.container.audio_fits();
        if self.has_audio() && !audios.contains(&self.audio) {
            return Err(PlanError::Audio {
                container: self.container.name(),
                codec: self.audio.name(),
                fits,
            });
        }
        if self.hws.is_empty() {
            return Err(PlanError::Encoder {
                encoder: "chosen",
                codec: self.video.name(),
            });
        }
        Ok(())
    }

    pub fn has_audio(&self) -> bool {
        !self.container.animated() && (self.system.is_some() || self.microphone.is_some())
    }
}

pub fn candidates(
    encoder: Encoder,
    container: Container,
    codec: VideoCodec,
) -> Result<Vec<Hw>, PlanError> {
    if container.animated() {
        return Ok(vec![Hw::Lossless]);
    }
    let want: &[Hw] = match encoder {
        Encoder::Auto => &[Hw::Vaapi, Hw::Nvenc, Hw::Vulkan, Hw::Software],
        Encoder::Vaapi => &[Hw::Vaapi],
        Encoder::Nvenc => &[Hw::Nvenc],
        Encoder::Vulkan => &[Hw::Vulkan],
        Encoder::Software => &[Hw::Software],
    };
    let out: Vec<Hw> = want
        .iter()
        .copied()
        .filter(|hw| encoder_name(*hw, codec).is_some())
        .filter(|hw| *hw != Hw::Vaapi || render_node().is_some())
        .collect();
    match (out.is_empty(), want.first()) {
        (true, Some(hw)) => Err(PlanError::Encoder {
            encoder: hw.name(),
            codec: codec.name(),
        }),
        _ => Ok(out),
    }
}

fn render_node() -> Option<PathBuf> {
    let mut nodes: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("renderD"))
        })
        .collect();
    nodes.sort();
    nodes.into_iter().next()
}

fn encoder_name(hw: Hw, codec: VideoCodec) -> Option<&'static str> {
    Some(match (hw, codec) {
        (Hw::Software, VideoCodec::H264) => "libx264",
        (Hw::Software, VideoCodec::Hevc) => "libx265",
        (Hw::Software, VideoCodec::Av1) => "libsvtav1",
        (Hw::Software, VideoCodec::Vp9) => "libvpx-vp9",
        (Hw::Vaapi, VideoCodec::H264) => "h264_vaapi",
        (Hw::Vaapi, VideoCodec::Hevc) => "hevc_vaapi",
        (Hw::Vaapi, VideoCodec::Av1) => "av1_vaapi",
        (Hw::Vaapi, VideoCodec::Vp9) => "vp9_vaapi",
        (Hw::Nvenc, VideoCodec::H264) => "h264_nvenc",
        (Hw::Nvenc, VideoCodec::Hevc) => "hevc_nvenc",
        (Hw::Nvenc, VideoCodec::Av1) => "av1_nvenc",
        (Hw::Vulkan, VideoCodec::H264) => "h264_vulkan",
        (Hw::Vulkan, VideoCodec::Hevc) => "hevc_vulkan",
        (Hw::Vulkan, VideoCodec::Av1) => "av1_vulkan",
        (Hw::Lossless, _) => "utvideo",
        (Hw::Nvenc | Hw::Vulkan, VideoCodec::Vp9) => return None,
    })
}

fn pick(q: Quality, small: u32, standard: u32, high: u32) -> String {
    match q {
        Quality::Small => small,
        Quality::Standard => standard,
        Quality::High => high,
    }
    .to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Bgr0,
    Rgba,
}

impl PixelFormat {
    fn name(self) -> &'static str {
        match self {
            PixelFormat::Bgr0 => "bgr0",
            PixelFormat::Rgba => "rgba",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Input {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub crop: Crop,
}

pub fn media_url(p: &Path) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    format!("file:{}", abs.display())
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|a| (*a).to_string()).collect()
}

pub fn segment_args(plan: &Plan, hw: Hw, input: &Input, out: &Path) -> Vec<String> {
    let q = plan.quality;
    let codec = plan.video;
    let mut a = s(&["-hide_banner", "-loglevel", "error", "-nostats"]);
    let upload = match hw {
        Hw::Vaapi => {
            if let Some(node) = render_node() {
                a.push("-vaapi_device".into());
                a.push(node.display().to_string());
            }
            ",format=nv12,hwupload"
        }
        Hw::Vulkan => {
            a.extend(s(&[
                "-init_hw_device",
                "vulkan=vk",
                "-filter_hw_device",
                "vk",
            ]));
            ",format=nv12,hwupload"
        }
        Hw::Software => ",format=yuv420p",
        Hw::Nvenc | Hw::Lossless => "",
    };
    a.extend(s(&["-f", "rawvideo", "-use_wallclock_as_timestamps", "1"]));
    a.extend(s(&["-pixel_format", input.format.name()]));
    a.push("-video_size".into());
    a.push(format!("{}x{}", input.width, input.height));
    a.extend(s(&["-i", "pipe:0"]));
    let mut sounds = Vec::new();
    if plan.has_audio() {
        for (device, vol) in [
            ("@DEFAULT_MONITOR@", plan.system),
            ("@DEFAULT_SOURCE@", plan.microphone),
        ] {
            if let Some(v) = vol {
                a.extend(s(&[
                    "-thread_queue_size",
                    "1024",
                    "-f",
                    "pulse",
                    "-i",
                    device,
                ]));
                sounds.push(v);
            }
        }
    }
    let c = input.crop;
    let mut graph = format!("[0:v]crop={}:{}:{}:{}{upload}[v]", c.w, c.h, c.x, c.y);
    for (i, v) in sounds.iter().enumerate() {
        graph.push_str(&format!(";[{}:a]volume={:.2}[a{i}]", i + 1, v.0));
    }
    match sounds.len() {
        0 => {}
        1 => graph.push_str(";[a0]anull[a]"),
        n => {
            let labels: String = (0..n).map(|i| format!("[a{i}]")).collect();
            graph.push_str(&format!(
                ";{labels}amix=inputs={n}:duration=longest:normalize=0[a]"
            ));
        }
    }
    a.extend(s(&["-filter_complex"]));
    a.push(graph);
    a.extend(s(&["-map", "[v]"]));
    if !sounds.is_empty() {
        a.extend(s(&["-map", "[a]", "-shortest"]));
    }
    a.extend(s(&["-fps_mode", "cfr", "-r"]));
    a.push(plan.fps.to_string());
    a.extend(s(&["-c:v", encoder_name(hw, codec).unwrap_or("libx264")]));
    a.extend(match (hw, codec) {
        (Hw::Lossless, _) => Vec::new(),
        (Hw::Software, VideoCodec::H264) => {
            let mut v = s(&["-preset", "veryfast", "-crf"]);
            v.push(pick(q, 28, 23, 18));
            v
        }
        (Hw::Software, VideoCodec::Hevc) => {
            let mut v = s(&["-preset", "ultrafast", "-crf"]);
            v.push(pick(q, 30, 26, 21));
            v
        }
        (Hw::Software, VideoCodec::Av1) => {
            let mut v = s(&["-preset", "10", "-crf"]);
            v.push(pick(q, 42, 34, 26));
            v
        }
        (Hw::Software, VideoCodec::Vp9) => {
            let mut v = s(&[
                "-deadline",
                "realtime",
                "-cpu-used",
                "8",
                "-row-mt",
                "1",
                "-b:v",
                "0",
                "-crf",
            ]);
            v.push(pick(q, 42, 34, 26));
            v
        }
        (Hw::Vaapi | Hw::Vulkan, VideoCodec::H264 | VideoCodec::Hevc) => {
            let mut v = s(&["-rc_mode", "CQP", "-qp"]);
            v.push(pick(q, 30, 24, 19));
            v
        }
        (Hw::Vaapi | Hw::Vulkan, VideoCodec::Av1 | VideoCodec::Vp9) => {
            let mut v = s(&["-rc_mode", "CQP", "-qp"]);
            v.push(pick(q, 160, 120, 90));
            v
        }
        (Hw::Nvenc, _) => {
            let mut v = s(&["-preset", "p4", "-rc", "vbr", "-b:v", "0", "-cq"]);
            v.push(pick(q, 32, 26, 20));
            v
        }
    });
    if !sounds.is_empty() {
        a.extend(match plan.audio {
            AudioCodec::Aac => s(&["-c:a", "aac", "-b:a"]),
            AudioCodec::Opus => s(&["-c:a", "libopus", "-b:a"]),
            AudioCodec::Flac => s(&["-c:a", "flac"]),
        });
        if plan.audio != AudioCodec::Flac {
            a.push(pick(q, 96, 160, 256) + "k");
        }
    }
    a.extend(s(&["-y"]));
    a.push(media_url(out));
    a
}

pub fn join_args(plan: &Plan, out: &Path) -> Vec<String> {
    let mut a = s(&[
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostats",
        "-f",
        "concat",
        "-safe",
        "0",
        "-protocol_whitelist",
        "file,pipe",
        "-i",
        "pipe:0",
    ]);
    let fps = plan.fps;
    let shrink = plan
        .clip
        .as_ref()
        .map(|c| format!("fps={fps},scale='min(iw,{})':-2:flags=lanczos", c.width))
        .unwrap_or_else(|| format!("fps={fps}"));
    if let Some(c) = &plan.clip {
        a.extend(s(&["-t"]));
        a.push(format!("{:.3}", c.length.as_secs_f64()));
    }
    match plan.container {
        Container::Gif => {
            a.extend(s(&["-filter_complex"]));
            a.push(format!(
                "[0:v]{shrink},split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:diff_mode=rectangle"
            ));
            a.extend(s(&["-loop", "0"]));
        }
        Container::Webp => {
            a.extend(s(&["-vf"]));
            a.push(shrink);
            a.extend(s(&["-c:v", "libwebp_anim", "-loop", "0", "-quality"]));
            a.push(pick(plan.quality, 60, 75, 90));
        }
        Container::Apng => {
            a.extend(s(&["-vf"]));
            a.push(shrink);
            a.extend(s(&["-c:v", "apng", "-plays", "0", "-f", "apng"]));
        }
        Container::Mp4 | Container::Mov => {
            a.extend(s(&["-c", "copy", "-movflags", "+faststart"]));
            if plan.video == VideoCodec::Hevc {
                a.extend(s(&["-tag:v", "hvc1"]));
            }
        }
        Container::Mkv | Container::Webm => a.extend(s(&["-c", "copy"])),
    }
    a.extend(s(&["-y"]));
    a.push(media_url(out));
    a
}

pub fn concat_list(parts: &[PathBuf]) -> Vec<u8> {
    let mut list = String::new();
    for p in parts {
        let quoted = media_url(p).replace('\'', "'\\''");
        list.push_str(&format!("file '{quoted}'\n"));
    }
    list.into_bytes()
}
