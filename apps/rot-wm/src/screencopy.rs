//! `wlr-screencopy-unstable-v1` v3: screenshots (grim) and screen sharing
//! (xdg-desktop-portal-wlr). This module is only the protocol front end:
//! frames become [`capture::Pending`] captures, rendered and answered by
//! `capture.rs` (shared with ext-image-copy-capture). Buffers are in the
//! output's scan-out orientation (mode size) — clients apply
//! `wl_output.transform`, as on wlroots. `copy` is served at the next
//! render pass, `copy_with_damage` after the next frame that changed
//! something (full-frame damage is reported). Sandboxed clients cannot
//! bind the global.

use std::sync::Mutex;

use smithay::backend::allocator::{Buffer as _, Fourcc};
use smithay::output::Output;
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};
use smithay::reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm};
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::utils::{Buffer as BufferCoord, Rectangle};

use crate::capture::{Pending, Reply, Target, What, output_size as buffer_size};
use crate::state::Rot;

const VERSION: u32 = 3;

pub struct FrameData {
    /// What the frame captures, fixed when it is created.
    info: Option<Target>,
    used: Mutex<bool>,
}

pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<Rot, ZwlrScreencopyManagerV1, ()>(VERSION, ());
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
            (region.size.w > 0 && region.size.h > 0).then_some(Target {
                what: What::Output(o),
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
        let What::Output(output) = info.what.clone() else {
            return;
        };
        rot.c.capture.push(Pending {
            reply: Reply::Wlr {
                frame: frame.clone(),
                with_damage,
            },
            buffer,
            target: info,
            wait_damage: with_damage,
        });
        // Make sure a render pass happens soon even if nothing changes
        // (plain `copy` must not wait for damage).
        if let Some(e) = rot.c.outputs.iter_mut().find(|e| e.output == output) {
            e.redraw.needed = true;
        }
        rot.queue_redraw(&output);
    }

    fn destroyed(
        rot: &mut Rot,
        _client: smithay::reexports::wayland_server::backend::ClientId,
        frame: &ZwlrScreencopyFrameV1,
        _data: &FrameData,
    ) {
        rot.c.capture.forget_wlr(frame);
    }
}

fn check_buffer(buffer: &WlBuffer, info: &Target) -> Result<(), String> {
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
