use clap::ValueEnum;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
    Jxl,
    Avif,
    Heic,
    Qoi,
    Tiff,
    Bmp,
    Tga,
    Ppm,
}

impl ImageFormat {
    pub fn codec(self) -> rot_codec::Format {
        match self {
            ImageFormat::Png => rot_codec::Format::Png,
            ImageFormat::Jpeg => rot_codec::Format::Jpeg,
            ImageFormat::Webp => rot_codec::Format::WebP,
            ImageFormat::Jxl => rot_codec::Format::Jxl,
            ImageFormat::Avif => rot_codec::Format::Avif,
            ImageFormat::Heic => rot_codec::Format::Heic,
            ImageFormat::Qoi => rot_codec::Format::Qoi,
            ImageFormat::Tiff => rot_codec::Format::Tiff,
            ImageFormat::Bmp => rot_codec::Format::Bmp,
            ImageFormat::Tga => rot_codec::Format::Tga,
            ImageFormat::Ppm => rot_codec::Format::Pnm,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    #[default]
    Mp4,
    Mkv,
    Webm,
    Mov,
    Gif,
    Webp,
    Apng,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    #[default]
    H264,
    Hevc,
    Av1,
    Vp9,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioCodec {
    #[default]
    Aac,
    Opus,
    Flac,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Small,
    #[default]
    Standard,
    High,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Encoder {
    #[default]
    Auto,
    Vaapi,
    Nvenc,
    Vulkan,
    Software,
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

    pub(crate) fn video_fits(self) -> (&'static [VideoCodec], &'static str) {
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

    pub(crate) fn audio_fits(self) -> (&'static [AudioCodec], &'static str) {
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
