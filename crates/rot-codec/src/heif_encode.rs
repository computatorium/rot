#![allow(
    unsafe_code,
    reason = "libheif-rs cannot set an image's matrix coefficients, and lossless RGB needs the identity matrix"
)]

use std::ffi::{CStr, c_int, c_void};

use anyhow::{Context, Result, bail};
use libheif_sys as lh;

use crate::Format;

const CHROMA: &CStr = c"chroma";
const FULL_CHROMA: &CStr = c"444";
const LOSSLESS: u8 = 100;
const AOM: &CStr = c"aom";

struct Owned<T>(*mut T, unsafe extern "C" fn(*mut T));

impl<T> Owned<T> {
    fn new(ptr: *mut T, free: unsafe extern "C" fn(*mut T), what: &str) -> Result<Self> {
        if ptr.is_null() {
            bail!("libheif could not allocate the {what}");
        }
        Ok(Owned(ptr, free))
    }
}

impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        unsafe { (self.1)(self.0) }
    }
}

unsafe extern "C" fn release_image(img: *mut lh::heif_image) {
    unsafe { lh::heif_image_release(img) }
}

fn check(e: lh::heif_error, what: &str) -> Result<()> {
    if e.code == lh::heif_error_code_heif_error_Ok {
        return Ok(());
    }
    let msg = if e.message.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(e.message) }
            .to_string_lossy()
            .into_owned()
    };
    bail!("{what}: {msg}")
}

unsafe extern "C" fn collect(
    _: *mut lh::heif_context,
    data: *const c_void,
    size: usize,
    out: *mut c_void,
) -> lh::heif_error {
    let out = unsafe { &mut *out.cast::<Vec<u8>>() };
    if size > 0 && !data.is_null() {
        out.extend_from_slice(unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) });
    }
    lh::heif_error {
        code: lh::heif_error_code_heif_error_Ok,
        subcode: lh::heif_suberror_code_heif_suberror_Unspecified,
        message: c"".as_ptr(),
    }
}

pub(crate) fn encode(format: Format, rgba: &[u8], w: u32, h: u32, quality: u8) -> Result<Vec<u8>> {
    let _lib = libheif_rs::LibHeif::new();
    let (wi, hi) = (c_int::try_from(w)?, c_int::try_from(h)?);
    if w == 0 || h == 0 || rgba.len() != w as usize * h as usize * 4 {
        bail!("pixel data does not match {w}x{h}");
    }
    let ext = format.extension();
    let compression = match format {
        Format::Avif => lh::heif_compression_format_heif_compression_AV1,
        _ => lh::heif_compression_format_heif_compression_HEVC,
    };
    let (chroma, pixels) = if crate::pixels::opaque(rgba) {
        (
            lh::heif_chroma_heif_chroma_interleaved_RGB,
            crate::pixels::drop_alpha(rgba),
        )
    } else {
        (lh::heif_chroma_heif_chroma_interleaved_RGBA, rgba.to_vec())
    };
    let row = pixels.len() / h as usize;

    let mut raw = std::ptr::null_mut();
    check(
        unsafe {
            lh::heif_image_create(
                wi,
                hi,
                lh::heif_colorspace_heif_colorspace_RGB,
                chroma,
                &mut raw,
            )
        },
        "HEIF image",
    )?;
    let img = Owned::new(raw, release_image, "image")?;
    let plane = lh::heif_channel_heif_channel_interleaved;
    check(
        unsafe { lh::heif_image_add_plane(img.0, plane, wi, hi, 8) },
        "HEIF plane",
    )?;
    let mut stride: c_int = 0;
    let base = unsafe { lh::heif_image_get_plane(img.0, plane, &mut stride) };
    let stride = usize::try_from(stride)?;
    if base.is_null() || stride < row {
        bail!("HEIF has no usable interleaved plane");
    }
    let dst = unsafe { std::slice::from_raw_parts_mut(base, stride * h as usize) };
    for (src, out) in pixels.chunks_exact(row).zip(dst.chunks_mut(stride)) {
        out.get_mut(..row)
            .context("HEIF row out of range")?
            .copy_from_slice(src);
    }

    if quality >= LOSSLESS {
        let nclx = Owned::new(
            unsafe { lh::heif_nclx_color_profile_alloc() },
            lh::heif_nclx_color_profile_free,
            "colour profile",
        )?;
        unsafe {
            (*nclx.0).matrix_coefficients =
                lh::heif_matrix_coefficients_heif_matrix_coefficients_RGB_GBR;
            (*nclx.0).full_range_flag = 1;
        }
        check(
            unsafe { lh::heif_image_set_nclx_color_profile(img.0, nclx.0) },
            "HEIF colour profile",
        )?;
    }

    let ctx = Owned::new(
        unsafe { lh::heif_context_alloc() },
        lh::heif_context_free,
        "context",
    )?;
    let mut aom: *const lh::heif_encoder_descriptor = std::ptr::null();
    if format == Format::Avif {
        unsafe { lh::heif_get_encoder_descriptors(compression, AOM.as_ptr(), &mut aom, 1) };
    }
    let mut raw = std::ptr::null_mut();
    let got = if aom.is_null() {
        unsafe { lh::heif_context_get_encoder_for_format(ctx.0, compression, &mut raw) }
    } else {
        unsafe { lh::heif_context_get_encoder(ctx.0, aom, &mut raw) }
    };
    check(got, &format!("no {ext} encoder in libheif"))?;
    let enc = Owned::new(raw, lh::heif_encoder_release, "encoder")?;
    if quality >= LOSSLESS {
        check(
            unsafe { lh::heif_encoder_set_lossless(enc.0, 1) },
            "encoder quality",
        )?;
    } else {
        check(
            unsafe { lh::heif_encoder_set_lossy_quality(enc.0, c_int::from(quality)) },
            "encoder quality",
        )?;
    }
    check(
        unsafe {
            lh::heif_encoder_set_parameter_string(enc.0, CHROMA.as_ptr(), FULL_CHROMA.as_ptr())
        },
        "encoder chroma",
    )?;
    check(
        unsafe {
            lh::heif_context_encode_image(
                ctx.0,
                img.0,
                enc.0,
                std::ptr::null(),
                std::ptr::null_mut(),
            )
        },
        &format!("encoding the {ext}"),
    )?;
    let mut out: Vec<u8> = Vec::new();
    let mut writer = lh::heif_writer {
        writer_api_version: 1,
        write: Some(collect),
    };
    check(
        unsafe { lh::heif_context_write(ctx.0, &mut writer, (&raw mut out).cast::<c_void>()) },
        &format!("writing the {ext}"),
    )?;
    Ok(out)
}
