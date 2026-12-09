//! `wlr-screencopy-unstable-v1` v3: screenshots (grim) and screen sharing
//! (xdg-desktop-portal-wlr).
//!
//! A capture renders the output's elements once more into the client's
//! buffer: a dmabuf is rendered into directly (no copy); an shm buffer
//! gets an offscreen render plus one GPU→CPU readback. Buffers are in the
//! output's scan-out orientation (mode size, output transform applied) —
//! clients apply `wl_output.transform`, as on wlroots. `copy` is served
//! at the next render pass, `copy_with_damage` after the next frame that
//! actually changed something (full-frame damage is reported). While the
//! session is locked the capture shows the lock screen, never the session.
//! Sandboxed clients cannot bind the global.

use std::sync::Mutex;
use std::time::Duration;

use smithay::backend::allocator::{Buffer as _, Fourcc};
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::{GlesRenderbuffer, GlesRenderer};
use smithay::backend::renderer::{Bind, ExportMem, Offscreen};
use smithay::output::Output;
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};
use smithay::reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm};
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::utils::{Buffer as BufferCoord, Physical, Rectangle, Size, Transform};
use smithay::wayland::shm::with_buffer_contents_mut;
use tracing::{debug, warn};

use crate::state::{Core, Rot};

const VERSION: u32 = 3;

/// What a frame captures, fixed when it is created.
#[derive(Clone, Debug)]
pub struct FrameInfo {
    output: Output,
    /// Capture area in buffer (scan-out) pixels.
    region: Rectangle<i32, BufferCoord>,
    /// Whole output in buffer pixels.
    full: Size<i32, BufferCoord>,
    cursor: bool,
}

pub struct FrameData {
    info: Option<FrameInfo>,
    used: Mutex<bool>,
}

struct Pending {
    frame: ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
    with_damage: bool,
}

#[derive(Default)]
pub struct Screencopy {
    pending: Vec<Pending>,
}

impl Screencopy {
    pub fn new(dh: &DisplayHandle) -> Screencopy {
        dh.create_global::<Rot, ZwlrScreencopyManagerV1, ()>(VERSION, ());
        Screencopy::default()
    }

    /// The output went away: its pending captures fail.
    pub fn output_removed(&mut self, output: &Output) {
        self.pending.retain(|p| {
            let mine = frame_info(&p.frame).is_none_or(|i| &i.output == output);
            if mine {
                p.frame.failed();
            }
            !mine
        });
    }
}

fn frame_info(f: &ZwlrScreencopyFrameV1) -> Option<&FrameInfo> {
    f.data::<FrameData>().and_then(|d| d.info.as_ref())
}

/// Output size in buffer pixels (mode size; the transform is applied by
/// rendering).
fn buffer_size(o: &Output) -> Option<Size<i32, BufferCoord>> {
    let m = o.current_mode()?;
    Some(Size::from((m.size.w, m.size.h)))
}

/// Logical output-local rectangle → buffer pixels.
fn region_to_buffer(
    o: &Output,
    r: Rectangle<i32, smithay::utils::Logical>,
) -> Option<Rectangle<i32, BufferCoord>> {
    let full = buffer_size(o)?;
    let scale = o.current_scale().fractional_scale();
    let t = o.current_transform();
    let phys = r.to_f64().to_physical(scale).to_i32_round::<i32>();
    let logical_size = t.transform_size(full);
    let rb = Rectangle::<i32, BufferCoord>::new(
        (phys.loc.x, phys.loc.y).into(),
        (phys.size.w, phys.size.h).into(),
    );
    let rb = t.invert().transform_rect_in(rb, &logical_size);
    rb.intersection(Rectangle::from_size(full))
}

fn init_frame(
    rot: &mut Rot,
    frame: New<ZwlrScreencopyFrameV1>,
    output: Option<Output>,
    cursor: bool,
    region: Option<Rectangle<i32, smithay::utils::Logical>>,
    data_init: &mut DataInit<'_, Rot>,
) {
    let info = output
        .filter(|o| rot.c.output_id(o).is_some())
        .and_then(|o| {
            let full = buffer_size(&o)?;
            let region = match region {
                Some(r) => region_to_buffer(&o, r)?,
                None => Rectangle::from_size(full),
            };
            (region.size.w > 0 && region.size.h > 0).then_some(FrameInfo {
                output: o,
                region,
                full,
                cursor,
            })
        });
    let frame = data_init.init(
        frame,
        FrameData {
            info: info.clone(),
            used: Mutex::new(false),
        },
    );
    let Some(info) = info else {
        frame.failed();
        return;
    };
    let (w, h) = (info.region.size.w as u32, info.region.size.h as u32);
    frame.buffer(wl_shm::Format::Xrgb8888, w, h, w * 4);
    if frame.version() >= 3 {
        // Whole-output captures can be rendered straight into a dmabuf.
        if info.region.size == info.full {
            frame.linux_dmabuf(Fourcc::Xrgb8888 as u32, w, h);
        }
        frame.buffer_done();
    }
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for Rot {
    fn bind(
        _rot: &mut Rot,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Rot>,
    ) {
        init.init(resource, ());
    }

    fn can_view(client: Client, _data: &()) -> bool {
        crate::protocols::unrestricted(&client)
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Rot {
    fn request(
        rot: &mut Rot,
        _client: &Client,
        _m: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Rot>,
    ) {
        use zwlr_screencopy_manager_v1::Request as R;
        match request {
            R::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => {
                let o = Output::from_resource(&output);
                init_frame(rot, frame, o, overlay_cursor != 0, None, init);
            }
            R::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => {
                let o = Output::from_resource(&output);
                let r = Rectangle::new((x, y).into(), (width, height).into());
                init_frame(rot, frame, o, overlay_cursor != 0, Some(r), init);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for Rot {
    fn request(
        rot: &mut Rot,
        _client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
        use zwlr_screencopy_frame_v1::Request as R;
        let (buffer, with_damage) = match request {
            R::Copy { buffer } => (buffer, false),
            R::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        let Ok(mut used) = data.used.lock() else {
            return;
        };
        if *used {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::AlreadyUsed,
                "frame already used",
            );
            return;
        }
        *used = true;
        let Some(info) = data.info.clone() else {
            frame.failed();
            return;
        };
        if let Err(e) = check_buffer(&buffer, &info) {
            frame.post_error(zwlr_screencopy_frame_v1::Error::InvalidBuffer, e);
            return;
        }
        rot.c.screencopy.pending.push(Pending {
            frame: frame.clone(),
            buffer,
            with_damage,
        });
        // Make sure a render pass happens soon even if nothing changes
        // (plain `copy` must not wait for damage).
        if let Some(e) = rot.c.outputs.iter_mut().find(|e| e.output == info.output) {
            e.redraw.needed = true;
        }
        rot.queue_redraw(&info.output);
    }

    fn destroyed(
        rot: &mut Rot,
        _client: smithay::reexports::wayland_server::backend::ClientId,
        frame: &ZwlrScreencopyFrameV1,
        _data: &FrameData,
    ) {
        rot.c.screencopy.pending.retain(|p| &p.frame != frame);
    }
}

fn check_buffer(buffer: &WlBuffer, info: &FrameInfo) -> Result<(), String> {
    let (w, h) = (info.region.size.w, info.region.size.h);
    if let Ok(d) = smithay::wayland::dmabuf::get_dmabuf(buffer) {
        let s = d.size();
        if info.region.size != info.full || (s.w, s.h) != (w, h) {
            return Err(format!("dmabuf must be {w}x{h} and capture a whole output"));
        }
        return Ok(());
    }
    let r = smithay::wayland::shm::with_buffer_contents(buffer, |_, len, b| {
        if b.format != wl_shm::Format::Xrgb8888 && b.format != wl_shm::Format::Argb8888 {
            return Err(format!("unsupported shm format {:?}", b.format));
        }
        if b.width != w || b.height != h || b.stride < w * 4 {
            return Err(format!(
                "shm buffer {}x{} stride {}, need {w}x{h} stride >= {}",
                b.width,
                b.height,
                b.stride,
                w * 4
            ));
        }
        let end = b.offset as usize + (b.stride as usize) * (h as usize);
        if end > len {
            return Err("shm buffer exceeds its pool".into());
        }
        Ok(())
    });
    match r {
        Ok(x) => x,
        Err(e) => Err(format!("not an shm or dmabuf buffer: {e:?}")),
    }
}

/// Serve pending captures of `output` (called by the backend after each
/// render pass, `damaged` = the frame changed something).
pub fn serve(c: &mut Core, renderer: &mut GlesRenderer, output: &Output, damaged: bool) {
    if c.screencopy.pending.is_empty() {
        return;
    }
    let mut todo = Vec::new();
    c.screencopy.pending.retain(|p| {
        let mine = frame_info(&p.frame).is_some_and(|i| &i.output == output);
        if mine && (damaged || !p.with_damage) {
            todo.push(Pending {
                frame: p.frame.clone(),
                buffer: p.buffer.clone(),
                with_damage: p.with_damage,
            });
            false
        } else {
            true
        }
    });
    for p in todo {
        let Some(info) = frame_info(&p.frame).cloned() else {
            continue;
        };
        match copy(c, renderer, &info, &p.buffer) {
            Ok(()) => {
                p.frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
                if p.with_damage {
                    p.frame
                        .damage(0, 0, info.region.size.w as u32, info.region.size.h as u32);
                }
                let t: Duration = c.clock.now().into();
                let secs = t.as_secs();
                p.frame.ready(
                    (secs >> 32) as u32,
                    (secs & 0xffff_ffff) as u32,
                    t.subsec_nanos(),
                );
            }
            Err(e) => {
                debug!(error = %e, "screencopy failed");
                p.frame.failed();
            }
        }
    }
}

fn copy(
    c: &mut Core,
    r: &mut GlesRenderer,
    info: &FrameInfo,
    buffer: &WlBuffer,
) -> Result<(), String> {
    let o = &info.output;
    let scale = o.current_scale().fractional_scale();
    let transform: Transform = o.current_transform();
    let size: Size<i32, Physical> = (info.full.w, info.full.h).into();
    let mut elements = std::mem::take(&mut c.elements);
    let clear = crate::render::output_elements(c, r, o, info.cursor, &mut elements);
    let mut dt = OutputDamageTracker::new(size, scale, transform);
    let result = if let Ok(d) = smithay::wayland::dmabuf::get_dmabuf(buffer) {
        let mut d = d.clone();
        let mut fb = r.bind(&mut d).map_err(|e| format!("bind dmabuf: {e:?}"))?;
        let res = dt
            .render_output(r, &mut fb, 0, &elements, clear)
            .map_err(|e| format!("render: {e:?}"))?;
        res.sync.wait().map_err(|e| format!("sync: {e:?}"))
    } else {
        let mut rb: GlesRenderbuffer = r
            .create_buffer(Fourcc::Xrgb8888, info.full)
            .map_err(|e| format!("offscreen buffer: {e:?}"))?;
        let mut fb = r.bind(&mut rb).map_err(|e| format!("bind: {e:?}"))?;
        dt.render_output(r, &mut fb, 0, &elements, clear)
            .map_err(|e| format!("render: {e:?}"))?;
        let mapping = r
            .copy_framebuffer(&fb, info.region, Fourcc::Xrgb8888)
            .map_err(|e| format!("readback: {e:?}"))?;
        drop(fb);
        let pixels = r.map_texture(&mapping).map_err(|e| format!("map: {e:?}"))?;
        let (w, h) = (info.region.size.w as usize, info.region.size.h as usize);
        with_buffer_contents_mut(buffer, |ptr, len, b| {
            let stride = b.stride as usize;
            for y in 0..h {
                let dst = b.offset as usize + y * stride;
                let src = y * w * 4;
                if dst + w * 4 > len || src + w * 4 > pixels.len() {
                    break;
                }
                // SAFETY: bounds checked against the pool length above; the
                // pool mapping is valid for the duration of the closure.
                unsafe {
                    std::ptr::copy_nonoverlapping(pixels.as_ptr().add(src), ptr.add(dst), w * 4);
                }
            }
        })
        .map_err(|e| format!("shm access: {e:?}"))
    };
    elements.clear();
    c.elements = elements;
    if let Err(e) = &result {
        warn!(output = %o.name(), error = %e, "screencopy");
    }
    result
}
