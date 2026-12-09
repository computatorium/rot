use std::io::Cursor;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat};

use crate::{Decoded, EncodeOptions, Format, Frame, SOURCE_MAX_PIXELS};

const ALLOC_MAX: u64 = 2 << 30;
const ANIMATION_MAX_BYTES: usize = 512 << 20;

fn limits() -> image::Limits {
    let mut l = image::Limits::default();
    l.max_alloc = Some(ALLOC_MAX);
    l.max_image_width = Some(1 << 16);
    l.max_image_height = Some(1 << 16);
    l
}

fn check_dims((w, h): (u32, u32)) -> Result<()> {
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > SOURCE_MAX_PIXELS {
        bail!("image size {w}x{h} is outside the accepted range");
    }
    Ok(())
}

fn srgb_oetf(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
}

fn to_rgba8(img: &DynamicImage) -> Vec<u8> {
    use image::ColorType::{Rgb32F, Rgba32F};
    if matches!(img.color(), Rgb32F | Rgba32F) {
        img.to_rgba32f()
            .into_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                [
                    srgb_oetf(p[0]),
                    srgb_oetf(p[1]),
                    srgb_oetf(p[2]),
                    (p[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                ]
            })
            .collect()
    } else {
        img.to_rgba8().into_raw()
    }
}

fn still(img: &DynamicImage) -> Result<Frame> {
    Frame::new(img.width(), img.height(), to_rgba8(img)).context("image pixel data")
}

fn animation(frames: image::Frames<'_>) -> Result<Vec<Frame>> {
    let mut out = Vec::new();
    let mut bytes = 0usize;
    for f in frames {
        let f = f.context("decoding an animation frame")?;
        let (num, den) = f.delay().numer_denom_ms();
        let delay = Duration::from_millis(u64::from(num) / u64::from(den.max(1)));
        let buf = f.into_buffer();
        let (w, h) = buf.dimensions();
        bytes += buf.as_raw().len();
        if !out.is_empty() && bytes > ANIMATION_MAX_BYTES {
            break;
        }
        let mut fr = Frame::new(w, h, buf.into_raw()).context("animation frame")?;
        fr.delay = delay;
        out.push(fr);
    }
    if out.is_empty() {
        bail!("animation has no frames");
    }
    Ok(out)
}

pub(crate) fn decode(bytes: &[u8], fmt: ImageFormat) -> Result<Decoded> {
    let cur = Cursor::new(bytes);
    let orientation = exif_orientation(bytes);
    let (frames, icc) = match fmt {
        ImageFormat::Gif => {
            let mut d = GifDecoder::new(cur).context("reading the GIF header")?;
            check_dims(d.dimensions())?;
            d.set_limits(limits())?;
            (animation(d.into_frames())?, None)
        }
        ImageFormat::WebP => {
            let mut d = WebPDecoder::new(cur).context("reading the WebP header")?;
            check_dims(d.dimensions())?;
            d.set_limits(limits())?;
            let icc = d.icc_profile()?;
            if d.has_animation() {
                (animation(d.into_frames())?, icc)
            } else {
                (vec![still(&DynamicImage::from_decoder(d)?)?], icc)
            }
        }
        ImageFormat::Png => {
            let mut d = PngDecoder::new(cur).context("reading the PNG header")?;
            check_dims(d.dimensions())?;
            d.set_limits(limits())?;
            let icc = d.icc_profile()?;
            if d.is_apng()? {
                (animation(d.apng()?.into_frames())?, icc)
            } else {
                (vec![still(&DynamicImage::from_decoder(d)?)?], icc)
            }
        }
        _ => {
            let mut d = image::ImageReader::with_format(cur, fmt)
                .into_decoder()
                .context("reading the image header")?;
            check_dims(d.dimensions())?;
            d.set_limits(limits())?;
            let icc = d.icc_profile()?;
            (vec![still(&DynamicImage::from_decoder(d)?)?], icc)
        }
    };
    Ok(Decoded {
        frames,
        icc,
        exif_orientation: orientation,
    })
}

pub(crate) fn guess(bytes: &[u8]) -> Option<ImageFormat> {
    image::guess_format(bytes).ok()
}

pub(crate) fn exif_orientation(bytes: &[u8]) -> u8 {
    let Ok(e) = exif::Reader::new().read_from_container(&mut Cursor::new(bytes)) else {
        return 1;
    };
    e.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .and_then(|v| u8::try_from(v).ok())
        .filter(|v| (1..=8).contains(v))
        .unwrap_or(1)
}

pub fn exif_fields(bytes: &[u8]) -> Vec<(String, String)> {
    let Ok(e) = exif::Reader::new().read_from_container(&mut Cursor::new(bytes)) else {
        return Vec::new();
    };
    e.fields()
        .map(|f| {
            (
                f.tag.to_string(),
                f.display_value().with_unit(&e).to_string(),
            )
        })
        .collect()
}

pub fn to_srgb(frame: &mut Frame, icc: &[u8]) -> Result<()> {
    use lcms2::{Flags, Intent, PixelFormat, Profile, Transform};
    let src = Profile::new_icc(icc).map_err(|e| anyhow!("reading the ICC profile: {e}"))?;
    let dst = Profile::new_srgb();
    let t = Transform::new_flags(
        &src,
        PixelFormat::RGBA_8,
        &dst,
        PixelFormat::RGBA_8,
        Intent::Perceptual,
        Flags::COPY_ALPHA,
    )
    .map_err(|e| anyhow!("building the colour transform: {e}"))?;
    let px: &mut [[u8; 4]] = frame.rgba.as_chunks_mut::<4>().0;
    t.transform_in_place(px);
    Ok(())
}

pub(crate) fn encode(
    format: Format,
    rgba: &[u8],
    w: u32,
    h: u32,
    opts: &EncodeOptions,
) -> Result<Vec<u8>> {
    if w == 0 || h == 0 || rgba.len() as u64 != u64::from(w) * u64::from(h) * 4 {
        bail!("pixel data does not match {w}x{h}");
    }
    let img = image::RgbaImage::from_raw(w, h, rgba.to_vec()).context("pixel data")?;
    let mut out = Cursor::new(Vec::new());
    match format {
        Format::Png => bail!("PNG is encoded by the core encoder"),
        Format::Jpeg => {
            let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut out,
                opts.quality.clamp(1, 100),
            )
            .encode_image(&rgb)?;
        }
        Format::Gif => DynamicImage::ImageRgba8(img).write_to(&mut out, ImageFormat::Gif)?,
        Format::WebP => DynamicImage::ImageRgba8(img).write_to(&mut out, ImageFormat::WebP)?,
        Format::Bmp => DynamicImage::ImageRgba8(img).write_to(&mut out, ImageFormat::Bmp)?,
        Format::Tiff => DynamicImage::ImageRgba8(img).write_to(&mut out, ImageFormat::Tiff)?,
        Format::Ico => DynamicImage::ImageRgba8(img).write_to(&mut out, ImageFormat::Ico)?,
        Format::Tga => DynamicImage::ImageRgba8(img).write_to(&mut out, ImageFormat::Tga)?,
        Format::Qoi => DynamicImage::ImageRgba8(img).write_to(&mut out, ImageFormat::Qoi)?,
        Format::Pnm => DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(img).to_rgb8())
            .write_to(&mut out, ImageFormat::Pnm)?,
    }
    Ok(out.into_inner())
}
