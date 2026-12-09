//! DRM/KMS backend: libseat session, udev hotplug, libinput, and every
//! GPU of the seat. The primary GPU renders everything (GLES through
//! Smithay's `GpuManager`); displays on other GPUs — the dGPU's HDMI port
//! on a hybrid laptop, a DisplayLink adapter — are rendered on the primary
//! and copied over by the multi-GPU renderer. Each driven connector is one
//! `DrmOutput` (damage-tracked; planes and direct scan-out where the
//! hardware allows).
//!
//! Failure policy: a device, connector or commit that fails is logged and
//! skipped or retried; it never takes the session down. A surface that
//! keeps failing (typically after another DRM master changed the CRTC
//! routing while we were switched away) gets the device state reset.
//!
//! Gaming path: every output gets dmabuf feedback with a scan-out tranche
//! (formats its planes can display), so fullscreen clients that allocate
//! from it are put on a plane directly (no composition copy). Explicit sync
//! (linux-drm-syncobj-v1) is offered when the primary GPU supports syncobj
//! eventfds. VRR follows `[[output]] vrr`. The cursor goes to the hardware
//! cursor plane when the driver offers one. NVIDIA: overlay planes are not
//! used (unreliable on that driver); primary and cursor planes are.
//!
//! Outputs can be switched off (`[[output]] enable = false`, or an
//! output-management client): the CRTC is released and the connector is
//! kept as an [`OffHead`](super::OffHead) until it is enabled again.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use smithay::backend::allocator::Fourcc;
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::format::FormatSet;
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::drm::compositor::FrameFlags;
use smithay::backend::drm::exporter::gbm::{GbmFramebufferExporter, NodeFilter};
use smithay::backend::drm::output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements};
use smithay::backend::drm::{
    DrmDevice, DrmDeviceFd, DrmEvent, DrmEventMetadata, DrmEventTime, DrmNode, NodeType,
};
use smithay::backend::egl::context::ContextPriority;
use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
use smithay::backend::input::InputEvent;
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::multigpu::gbm::GbmGlesBackend;
use smithay::backend::renderer::multigpu::{GpuManager, MultiRenderer};
use smithay::backend::renderer::{Bind, ImportDma, ImportMemWl};
use smithay::backend::session::libseat::{LibSeatSession, LibSeatSessionNotifier};
use smithay::backend::session::{Event as SessionEvent, Session};
use smithay::backend::udev::{UdevBackend, UdevEvent, all_gpus, primary_gpu};
use smithay::desktop::utils::OutputPresentationFeedback;
use smithay::output::{Mode as WlMode, Output, PhysicalProperties};
use smithay::reexports::calloop::{EventLoop, RegistrationToken};
use smithay::reexports::drm::Device as _;
use smithay::reexports::drm::control::{Device as _, ModeTypeFlags, connector, crtc};
use smithay::reexports::input::{self as libinput, DeviceCapability, Libinput};
use smithay::reexports::rustix::fs::OFlags;
use smithay::reexports::wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags;
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::DeviceFd;
use smithay::wayland::dmabuf::DmabufFeedbackBuilder;
use smithay::wayland::presentation::Refresh;
use tracing::{debug, error, info, warn};

use super::{Backend, OffHead, SurfaceFeedback, finish_after, refresh_interval, take_feedback};
use crate::config::{AccelProfile, ModeSpec, Pointer};
use crate::outman::ModeInfo;
use crate::render::{RotElement, RotRenderer};
use crate::state::{Core, Rot};

const COLOR_FORMATS: &[Fourcc] = &[Fourcc::Argb8888, Fourcc::Abgr8888];
/// Consecutive failed frames after which the device state is reset.
const RESET_AFTER_FAILURES: u32 = 3;

type Api = GbmGlesBackend<GlesRenderer, DrmDeviceFd>;
type Multi<'a> = MultiRenderer<'a, 'a, Api, Api>;
type Alloc = GbmAllocator<DrmDeviceFd>;
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;
type Feedback = Option<OutputPresentationFeedback>;

struct Surface {
    output: Output,
    connector: connector::Handle,
    drm_output: DrmOutput<Alloc, Exporter, Feedback, DrmDeviceFd>,
    global: GlobalId,
    /// Consecutive failed frames (logs only the first; resets the device
    /// state at [`RESET_AFTER_FAILURES`]).
    failures: u32,
    feedback: Option<SurfaceFeedback>,
    /// The connector can switch adaptive sync without a modeset.
    vrr_capable: bool,
    /// Last tearing decision (for logging changes only).
    tearing: bool,
    /// Gamma ramp set by a gamma-control client (red, green, blue
    /// concatenated), re-applied after modesets and resume.
    gamma: Option<Vec<u16>>,
}

/// One DRM device (a GPU, or a display-only device such as DisplayLink).
struct Device {
    drm: DrmOutputManager<Alloc, Exporter, Feedback, DrmDeviceFd>,
    /// This device's own render node, if it can render.
    render_node: Option<DrmNode>,
    surfaces: HashMap<crtc::Handle, Surface>,
    /// Connected connectors that are switched off, with their names.
    off: HashMap<connector::Handle, String>,
    token: RegistrationToken,
}

pub struct UdevData {
    session: LibSeatSession,
    /// Render node of the primary GPU (renders every output).
    primary: DrmNode,
    gpus: GpuManager<Api>,
    /// By primary (card) node.
    devices: HashMap<DrmNode, Device>,
    libinput: Libinput,
    inputs: Vec<libinput::Device>,
}

impl UdevData {
    pub fn seat_name(&self) -> String {
        self.session.seat()
    }

    pub fn change_vt(&mut self, vt: i32) {
        if let Err(e) = self.session.change_vt(vt) {
            warn!(vt, error = %e, "VT switch failed");
        }
    }

    /// Run `f` with the primary GPU's renderer.
    pub fn with_renderer<T>(&mut self, f: impl FnOnce(&mut GlesRenderer) -> T) -> Option<T> {
        let mut r = self.gpus.single_renderer(&self.primary).ok()?;
        Some(f(r.as_mut()))
    }

    pub fn import_dmabuf(&mut self, dmabuf: &Dmabuf) -> bool {
        let primary = self.primary;
        let ok = self
            .gpus
            .single_renderer(&primary)
            .is_ok_and(|mut r| r.import_dmabuf(dmabuf, None).is_ok());
        if ok && dmabuf.node().is_none() {
            dmabuf.set_node(primary);
        }
        ok
    }

    /// Import a committed buffer onto the GPUs that will need it (only
    /// when outputs of other GPUs exist).
    pub fn early_import(&mut self, surface: &WlSurface) {
        let primary = self.primary;
        if self
            .devices
            .values()
            .all(|d| d.render_node.is_none_or(|n| n == primary))
        {
            return;
        }
        if let Err(e) = self.gpus.early_import(primary, surface) {
            debug!(error = %e, "early buffer import");
        }
    }

    pub fn set_leds(&mut self, leds: smithay::input::keyboard::LedState) {
        for d in &mut self.inputs {
            if d.has_capability(DeviceCapability::Keyboard) {
                d.led_update(leds.into());
            }
        }
    }

    pub fn configure_devices(&mut self, p: &Pointer) {
        for d in &mut self.inputs {
            configure_device(d, p);
        }
    }

    /// (device, crtc) driving `output`.
    fn locate(&self, output: &Output) -> Option<(DrmNode, crtc::Handle)> {
        self.devices.iter().find_map(|(n, d)| {
            d.surfaces
                .iter()
                .find(|(_, s)| &s.output == output)
                .map(|(c, _)| (*n, *c))
        })
    }

    fn surface_mut(&mut self, output: &Output) -> Option<(&mut Device, crtc::Handle)> {
        let (n, c) = self.locate(output)?;
        Some((self.devices.get_mut(&n)?, c))
    }
}

fn configure_device(d: &mut libinput::Device, p: &Pointer) {
    if !d.has_capability(DeviceCapability::Pointer) {
        return;
    }
    if d.config_tap_finger_count() > 0 {
        let _ = d.config_tap_set_enabled(p.tap);
    }
    if d.config_accel_is_available() {
        let _ = d.config_accel_set_speed(p.accel_speed);
        let _ = d.config_accel_set_profile(match p.accel_profile {
            AccelProfile::Adaptive => libinput::AccelProfile::Adaptive,
            AccelProfile::Flat => libinput::AccelProfile::Flat,
        });
    }
    if d.config_scroll_has_natural_scroll() {
        let _ = d.config_scroll_set_natural_scroll_enabled(p.natural_scroll);
    }
    let _ = d.config_left_handed_set(p.left_handed);
}

/// Open the session and pick the primary GPU. Runs before the compositor
/// state exists (the seat name comes from the session).
pub fn create() -> Result<(Backend, LibSeatSessionNotifier)> {
    let (session, notifier) = LibSeatSession::new().map_err(|e| anyhow!("libseat session: {e}"))?;
    let seat = session.seat();
    let primary = primary_gpu(&seat)
        .ok()
        .flatten()
        .and_then(|p| DrmNode::from_path(p).ok())
        .or_else(|| {
            all_gpus(&seat)
                .ok()?
                .into_iter()
                .find_map(|p| DrmNode::from_path(p).ok())
        })
        .context("no GPU found")?;
    let primary = primary
        .node_with_type(NodeType::Render)
        .and_then(Result::ok)
        .unwrap_or(primary);
    info!(gpu = %primary, seat = %seat, "primary GPU");
    let gpus = GpuManager::new(GbmGlesBackend::with_factory(|display| {
        // High priority (where the driver allows) keeps composition ahead
        // of games competing for the GPU.
        let ctx = EGLContext::new_with_priority(display, ContextPriority::High)?;
        // SAFETY: the context is used only from the event-loop thread.
        #[expect(
            unsafe_code,
            reason = "GlesRenderer::new takes ownership of a raw EGL context"
        )]
        let renderer = unsafe { GlesRenderer::new(ctx) }?;
        Ok(renderer)
    }))
    .map_err(|e| anyhow!("GPU manager: {e}"))?;
    let libinput =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    let data = UdevData {
        session,
        primary,
        gpus,
        devices: HashMap::new(),
        libinput,
        inputs: Vec::new(),
    };
    Ok((Backend::Udev(Box::new(data)), notifier))
}

pub fn init(
    rot: &mut Rot,
    event_loop: &EventLoop<'static, Rot>,
    notifier: LibSeatSessionNotifier,
) -> Result<()> {
    let seat = rot.backend.seat_name();
    let Backend::Udev(u) = &mut rot.backend else {
        return Ok(());
    };
    u.libinput
        .udev_assign_seat(&seat)
        .map_err(|()| anyhow!("libinput could not assign seat {seat}"))?;
    let input = LibinputInputBackend::new(u.libinput.clone());
    event_loop
        .handle()
        .insert_source(input, |mut event, _, rot| {
            if let Backend::Udev(u) = &mut rot.backend {
                match &mut event {
                    InputEvent::DeviceAdded { device } => {
                        configure_device(device, &rot.c.config.raw.input.pointer);
                        u.inputs.push(device.clone());
                    }
                    InputEvent::DeviceRemoved { device } => u.inputs.retain(|d| d != device),
                    _ => {}
                }
            }
            rot.process_input_event(event);
        })
        .map_err(|e| anyhow!("{e}"))?;

    event_loop
        .handle()
        .insert_source(notifier, |event, _, rot| match event {
            SessionEvent::PauseSession => {
                info!("session paused (VT switched away)");
                if let Backend::Udev(u) = &mut rot.backend {
                    u.libinput.suspend();
                    for d in u.devices.values_mut() {
                        d.drm.pause();
                    }
                }
            }
            SessionEvent::ActivateSession => resume(rot),
        })
        .map_err(|e| anyhow!("{e}"))?;

    let udev = UdevBackend::new(&seat).context("udev")?;
    let mut devices: Vec<(libc::dev_t, std::path::PathBuf)> = udev
        .device_list()
        .map(|(d, p)| (d, p.to_path_buf()))
        .collect();
    // The primary GPU first: display-only devices borrow its allocator.
    let primary = u.primary;
    devices.sort_by_key(|(d, _)| !is_primary_dev(*d, primary));
    for (dev, path) in devices {
        if let Err(e) = device_added(rot, dev, &path) {
            warn!(device = %path.display(), error = %format!("{e:#}"), "skipping DRM device");
        }
    }
    let Backend::Udev(u) = &mut rot.backend else {
        return Ok(());
    };
    if u.gpus.single_renderer(&u.primary).is_err() {
        bail!("the primary GPU could not be initialized");
    }
    event_loop
        .handle()
        .insert_source(udev, |event, _, rot| match event {
            UdevEvent::Added { device_id, path } => {
                if let Err(e) = device_added(rot, device_id, &path) {
                    warn!(device = %path.display(), error = %format!("{e:#}"), "skipping DRM device");
                }
            }
            UdevEvent::Changed { device_id } => {
                if let Ok(node) = DrmNode::from_dev_id(device_id) {
                    scan_connectors(rot, node);
                }
            }
            UdevEvent::Removed { device_id } => {
                if let Ok(node) = DrmNode::from_dev_id(device_id) {
                    device_removed(rot, node);
                }
            }
        })
        .map_err(|e| anyhow!("{e}"))?;
    Ok(())
}

/// Whether the card node `dev` belongs to the primary GPU (render node).
fn is_primary_dev(dev: libc::dev_t, primary: DrmNode) -> bool {
    DrmNode::from_dev_id(dev).is_ok_and(|n| {
        n == primary || n.node_with_type(NodeType::Render).and_then(Result::ok) == Some(primary)
    })
}

/// The session is ours again (VT switched back, resume from suspend).
fn resume(rot: &mut Rot) {
    info!("session resumed");
    let nodes: Vec<DrmNode> = if let Backend::Udev(u) = &mut rot.backend {
        if u.libinput.resume().is_err() {
            error!("libinput resume failed");
        }
        for d in u.devices.values_mut() {
            if let Err(e) = d.drm.lock().activate(false) {
                error!(error = %e, "DRM activate failed");
            }
            for s in d.surfaces.values_mut() {
                s.failures = 0;
                apply_gamma(&d.drm, s);
            }
        }
        u.devices.keys().copied().collect()
    } else {
        return;
    };
    // Frames in flight were lost with the VT.
    for e in &mut rot.c.outputs {
        e.redraw.in_flight = false;
        if let Some(t) = e.redraw.timer.take() {
            rot.c.handle.remove(t);
        }
    }
    // Displays may have been plugged or unplugged meanwhile.
    for n in nodes {
        scan_connectors(rot, n);
    }
    rot.queue_redraw_all();
}

fn device_added(rot: &mut Rot, dev: libc::dev_t, path: &Path) -> Result<()> {
    let node = DrmNode::from_dev_id(dev)?;
    let Rot { backend, c } = rot;
    let Backend::Udev(u) = backend else {
        return Ok(());
    };
    if u.devices.contains_key(&node) {
        return Ok(());
    }
    let fd = u
        .session
        .open(
            path,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        )
        .map_err(|e| anyhow!("open {}: {e}", path.display()))?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (drm, notifier) = DrmDevice::new(fd.clone(), true).context("DRM device")?;
    let gbm = GbmDevice::new(fd.clone()).context("GBM device")?;

    // Can it render? Software rasterizers only count for the primary GPU
    // (a VM without 3D acceleration); elsewhere the device is display-only.
    let is_primary = is_primary_dev(dev, u.primary);
    let render_node = (|| {
        // SAFETY: the GBM device outlives the display (both are dropped
        // with the device).
        #[expect(
            unsafe_code,
            reason = "EGLDisplay::new borrows the GBM device by raw handle"
        )]
        let display = unsafe { EGLDisplay::new(gbm.clone()) }.ok()?;
        let egl = EGLDevice::device_for_display(&display).ok()?;
        if egl.is_software() && !is_primary {
            return None;
        }
        // Software EGL (llvmpipe) names no render node: use the device's.
        let rn = egl
            .try_get_render_node()
            .ok()
            .flatten()
            .or_else(|| node.node_with_type(NodeType::Render).and_then(Result::ok))
            .unwrap_or(node);
        u.gpus.as_mut().add_node(rn, gbm.clone()).ok()?;
        Some(rn)
    })();
    if is_primary && render_node != Some(u.primary) {
        // The primary GPU must render: a mismatch means EGL found
        // another node for it; use that one.
        match render_node {
            Some(rn) => {
                warn!(expected = %u.primary, found = %rn, "primary GPU render node differs; using EGL's");
                u.primary = rn;
            }
            None => bail!("the primary GPU cannot render"),
        }
    }
    let allocator = match render_node {
        Some(_) => GbmAllocator::new(
            gbm.clone(),
            GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
        ),
        None => u
            .devices
            .values()
            .find(|d| d.render_node == Some(u.primary))
            .map(|d| d.drm.allocator().clone())
            .context("display-only device before the primary GPU")?,
    };
    let exporter = GbmFramebufferExporter::new(
        gbm.clone(),
        render_node.map_or(NodeFilter::None, NodeFilter::Node),
    );
    let render_with = render_node.unwrap_or(u.primary);
    let render_formats: FormatSet = {
        let mut r = u
            .gpus
            .single_renderer(&render_with)
            .map_err(|e| anyhow!("renderer: {e}"))?;
        let gles: &mut GlesRenderer = r.as_mut();
        gles.egl_context()
            .dmabuf_render_formats()
            .iter()
            .filter(|f| {
                render_node.is_some() || f.modifier == smithay::backend::allocator::Modifier::Linear
            })
            .copied()
            .collect()
    };
    let manager = DrmOutputManager::new(
        drm,
        allocator,
        exporter,
        Some(gbm),
        COLOR_FORMATS.iter().copied(),
        render_formats,
    );

    if render_node == Some(u.primary) {
        // Client buffer formats, the dmabuf global and explicit sync
        // come from the primary GPU.
        let mut r = u
            .gpus
            .single_renderer(&u.primary)
            .map_err(|e| anyhow!("renderer: {e}"))?;
        c.shm_state.update_formats(r.shm_formats());
        let gles: &mut GlesRenderer = r.as_mut();
        c.capture.dma = Some(crate::capture::dma_constraints(
            u.primary,
            gles.egl_context().dmabuf_render_formats(),
        ));
        if c.dmabuf_global.is_none() {
            let fb = DmabufFeedbackBuilder::new(u.primary.dev_id(), r.dmabuf_formats())
                .build()
                .context("dmabuf feedback")?;
            c.dmabuf_global = Some(
                c.dmabuf
                    .create_global_with_default_feedback::<Rot>(&c.dh, &fb),
            );
        }
        if c.syncobj.is_none() && smithay::wayland::drm_syncobj::supports_syncobj_eventfd(&fd) {
            c.syncobj = Some(smithay::wayland::drm_syncobj::DrmSyncobjState::new::<Rot>(
                &c.dh, fd,
            ));
            info!("explicit sync (linux-drm-syncobj-v1) enabled");
        }
    }

    let token = c
        .handle
        .insert_source(notifier, move |event, meta, rot| match event {
            DrmEvent::VBlank(crtc) => vblank(rot, node, crtc, meta),
            DrmEvent::Error(e) => warn!(error = %e, "DRM event error"),
        })
        .map_err(|e| anyhow!("{e}"))?;
    u.devices.insert(
        node,
        Device {
            drm: manager,
            render_node,
            surfaces: HashMap::new(),
            off: HashMap::new(),
            token,
        },
    );
    info!(
        device = %path.display(),
        render = %render_node.map_or("none (rendered by the primary GPU)".into(), |n| n.to_string()),
        primary = is_primary,
        "DRM device ready"
    );
    scan_connectors(rot, node);
    Ok(())
}

fn device_removed(rot: &mut Rot, node: DrmNode) {
    let Backend::Udev(u) = &mut rot.backend else {
        return;
    };
    let Some(dev) = u.devices.remove(&node) else {
        return;
    };
    rot.c.handle.remove(dev.token);
    if let Some(rn) = dev.render_node {
        u.gpus.as_mut().remove_node(&rn);
    }
    let was_primary = dev.render_node == Some(u.primary);
    let outputs: Vec<Output> = dev.surfaces.values().map(|s| s.output.clone()).collect();
    for s in dev.surfaces.values() {
        rot.c.dh.remove_global::<Rot>(s.global.clone());
    }
    let off: Vec<String> = dev.off.values().cloned().collect();
    drop(dev);
    rot.c.heads_off.retain(|h| !off.contains(&h.name));
    for o in outputs {
        rot.remove_output(&o);
    }
    if was_primary {
        error!("the primary GPU was removed; outputs of other GPUs cannot be rendered");
    } else {
        info!(device = %node, "DRM device removed");
    }
    rot.outputs_changed();
}

fn pick_mode(
    info: &connector::Info,
    want: Option<ModeSpec>,
) -> Option<smithay::reexports::drm::control::Mode> {
    let modes = info.modes();
    if let Some(w) = want {
        let best = modes
            .iter()
            .filter(|m| {
                let (x, y) = m.size();
                x == w.width && y == w.height
            })
            .min_by(|a, b| match w.refresh {
                Some(hz) => (f64::from(a.vrefresh()) - hz)
                    .abs()
                    .total_cmp(&(f64::from(b.vrefresh()) - hz).abs()),
                None => b.vrefresh().cmp(&a.vrefresh()),
            });
        if let Some(m) = best {
            return Some(*m);
        }
        warn!(want = ?w, connector = ?info.interface(), "configured mode not offered; using preferred");
    }
    modes
        .iter()
        .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
        .or_else(|| modes.first())
        .copied()
}

fn connector_name(info: &connector::Info) -> String {
    format!("{}-{}", info.interface().as_str(), info.interface_id())
}

/// Make, model and serial of the display on a connector (EDID).
fn identity(dev: &DrmDevice, conn: connector::Handle) -> crate::edid::Identity {
    let blob = dev.get_properties(conn).ok().and_then(|props| {
        props.into_iter().find_map(|(h, v)| {
            let info = dev.get_property(h).ok()?;
            (info.name().to_str() == Ok("EDID")).then_some(v)
        })
    });
    blob.filter(|v| *v != 0)
        .and_then(|v| dev.get_property_blob(v).ok())
        .and_then(|b| crate::edid::parse(&b))
        .unwrap_or_else(|| crate::edid::Identity {
            make: "Unknown".into(),
            model: "Unknown".into(),
            serial: String::new(),
        })
}

/// Compare connector state with what we drive: add, remove, switch on
/// and off outputs of one device.
fn scan_connectors(rot: &mut Rot, node: DrmNode) {
    let Backend::Udev(u) = &mut rot.backend else {
        return;
    };
    let Some(dev) = u.devices.get_mut(&node) else {
        return;
    };
    let drm = dev.drm.device();
    let Ok(res) = drm.resource_handles() else {
        warn!(device = %node, "could not read DRM resources");
        return;
    };
    let infos: Vec<connector::Info> = res
        .connectors()
        .iter()
        .filter_map(|&c| drm.get_connector(c, true).ok())
        .collect();
    for info in infos {
        let conn = info.handle();
        let name = connector_name(&info);
        let connected = info.state() == connector::State::Connected;
        let enabled = rot.c.output_settings(&name).enabled;
        let Backend::Udev(u) = &mut rot.backend else {
            return;
        };
        let Some(dev) = u.devices.get_mut(&node) else {
            return;
        };
        let driven = dev
            .surfaces
            .iter()
            .find(|(_, s)| s.connector == conn)
            .map(|(c, _)| *c);
        let is_off = dev.off.contains_key(&conn);
        match (connected, driven, is_off) {
            (false, Some(crtc), _) => release(rot, node, crtc, false),
            (false, None, true) => forget_off(rot, node, conn),
            (true, Some(crtc), _) if !enabled => {
                release(rot, node, crtc, true);
            }
            (true, None, true) if enabled => {
                forget_off(rot, node, conn);
                connect_logged(rot, node, &info);
            }
            (true, None, false) => connect_logged(rot, node, &info),
            _ => {}
        }
    }
    rot.outputs_changed();
}

fn connect_logged(rot: &mut Rot, node: DrmNode, info: &connector::Info) {
    if let Err(e) = connect(rot, node, info) {
        warn!(connector = %connector_name(info), error = %format!("{e:#}"), "output not enabled");
    }
}

fn forget_off(rot: &mut Rot, node: DrmNode, conn: connector::Handle) {
    let Backend::Udev(u) = &mut rot.backend else {
        return;
    };
    if let Some(name) = u.devices.get_mut(&node).and_then(|d| d.off.remove(&conn)) {
        rot.c.heads_off.retain(|h| h.name != name);
    }
}

/// Stop driving a CRTC: disconnected, or switched off (`keep_off`: the
/// connector stays listed as a disabled head).
fn release(rot: &mut Rot, node: DrmNode, crtc: crtc::Handle, keep_off: bool) {
    let Backend::Udev(u) = &mut rot.backend else {
        return;
    };
    let Some(dev) = u.devices.get_mut(&node) else {
        return;
    };
    let Some(s) = dev.surfaces.remove(&crtc) else {
        return;
    };
    if let Err(e) = s.drm_output.with_compositor(|c| c.surface().clear()) {
        debug!(output = %s.output.name(), error = %e, "releasing CRTC");
    }
    rot.c.dh.remove_global::<Rot>(s.global.clone());
    let name = s.output.name();
    if keep_off {
        let head = off_head(&dev.drm, s.connector, &name);
        dev.off.insert(s.connector, name.clone());
        rot.c.heads_off.retain(|h| h.name != name);
        rot.c.heads_off.extend(head);
        info!(output = %name, "output switched off");
    }
    let output = s.output.clone();
    drop(s);
    rot.remove_output(&output);
}

fn off_head(
    drm: &DrmOutputManager<Alloc, Exporter, Feedback, DrmDeviceFd>,
    conn: connector::Handle,
    name: &str,
) -> Option<OffHead> {
    let dev = drm.device();
    let info = dev.get_connector(conn, false).ok()?;
    let id = identity(dev, conn);
    let modes: Vec<ModeInfo> = info
        .modes()
        .iter()
        .map(|m| ModeInfo::from(WlMode::from(*m)))
        .collect();
    let preferred = info
        .modes()
        .iter()
        .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
        .map(|m| ModeInfo::from(WlMode::from(*m)));
    let (w, h) = info.size().unwrap_or((0, 0));
    Some(OffHead {
        name: name.to_string(),
        description: format!("{} {} ({name})", id.make, id.model),
        physical: (w as i32, h as i32),
        modes,
        preferred,
    })
}

fn connect(rot: &mut Rot, node: DrmNode, info: &connector::Info) -> Result<()> {
    let name = connector_name(info);
    let settings = rot.c.output_settings(&name);
    let Rot { backend, c } = rot;
    let Backend::Udev(u) = backend else {
        return Ok(());
    };
    let primary = u.primary;
    let UdevData { gpus, devices, .. } = &mut **u;
    let dev = devices.get_mut(&node).context("device gone")?;
    if !settings.enabled {
        c.heads_off.retain(|h| h.name != name);
        c.heads_off.extend(off_head(&dev.drm, info.handle(), &name));
        dev.off.insert(info.handle(), name.clone());
        info!(output = %name, "output switched off by configuration");
        return Ok(());
    }
    let drm = dev.drm.device();
    let res = drm.resource_handles()?;
    // A CRTC no other output of this device uses that an encoder of this
    // connector reaches.
    let crtc = info
        .encoders()
        .iter()
        .filter_map(|e| drm.get_encoder(*e).ok())
        .flat_map(|e| res.filter_crtcs(e.possible_crtcs()))
        .find(|c| !dev.surfaces.contains_key(c))
        .context("no free CRTC")?;
    let mode = pick_mode(info, settings.mode).context("connector offers no modes")?;
    let wl_mode = WlMode::from(mode);
    let nvidia = drm.get_driver().is_ok_and(|d| {
        d.name().to_string_lossy().to_lowercase().contains("nvidia")
            || d.description()
                .to_string_lossy()
                .to_lowercase()
                .contains("nvidia")
    });
    let planes = drm.planes(&crtc).ok().map(|mut p| {
        if nvidia {
            p.overlay.clear();
        }
        p
    });
    let id = identity(drm, info.handle());
    let (mm_w, mm_h) = info.size().unwrap_or((0, 0));
    let output = Output::new(
        name.clone(),
        PhysicalProperties {
            size: (mm_w as i32, mm_h as i32).into(),
            subpixel: info.subpixel().into(),
            make: id.make,
            model: id.model,
            serial_number: id.serial,
        },
    );
    for m in info.modes() {
        output.add_mode(WlMode::from(*m));
    }
    output.set_preferred(wl_mode);
    output.change_current_state(Some(wl_mode), None, None, None);
    let global = output.create_global::<Rot>(&c.dh);
    let render_with = dev.render_node.unwrap_or(primary);
    let init = if render_with == primary {
        gpus.single_renderer(&primary)
            .map_err(|e| anyhow!("renderer: {e}"))
            .and_then(|mut r| {
                let gles: &mut GlesRenderer = r.as_mut();
                dev.drm
                    .lock()
                    .initialize_output::<_, RotElement<GlesRenderer>>(
                        crtc,
                        mode,
                        &[info.handle()],
                        &output,
                        planes,
                        gles,
                        &DrmOutputRenderElements::default(),
                    )
                    .map_err(|e| anyhow!("{e}"))
            })
    } else {
        gpus.single_renderer(&render_with)
            .map_err(|e| anyhow!("renderer: {e}"))
            .and_then(|mut r| {
                dev.drm
                    .lock()
                    .initialize_output::<_, RotElement<Multi<'_>>>(
                        crtc,
                        mode,
                        &[info.handle()],
                        &output,
                        planes,
                        &mut r,
                        &DrmOutputRenderElements::default(),
                    )
                    .map_err(|e| anyhow!("{e}"))
            })
    };
    let drm_output = match init {
        Ok(o) => o,
        Err(e) => {
            c.dh.remove_global::<Rot>(global);
            return Err(e);
        }
    };
    let feedback = drm_output.with_compositor(|comp| {
        output_feedback(gpus, primary, dev.render_node, node, comp.surface())
    });
    let vrr_capable = drm_output.with_compositor(|comp| {
        matches!(
            comp.vrr_supported(info.handle()),
            Ok(smithay::backend::drm::VrrSupport::Supported)
        )
    });
    dev.surfaces.insert(
        crtc,
        Surface {
            output: output.clone(),
            connector: info.handle(),
            drm_output,
            global,
            failures: 0,
            feedback,
            vrr_capable,
            tearing: false,
            gamma: None,
        },
    );
    info!(
        output = %name,
        description = %output.description(),
        mode = %format!("{}x{}@{}", wl_mode.size.w, wl_mode.size.h, mode.vrefresh()),
        gpu = %render_with,
        "connector enabled"
    );
    rot.add_output(output);
    Ok(())
}

/// Switch mode if the settings ask for a different one.
pub fn apply_mode(rot: &mut Rot, output: &Output, want: Option<ModeSpec>) -> Result<(), String> {
    let Backend::Udev(u) = &mut rot.backend else {
        return Ok(());
    };
    let primary = u.primary;
    let Some((node, crtc)) = u.locate(output) else {
        return Ok(());
    };
    let UdevData { gpus, devices, .. } = &mut **u;
    let Some(dev) = devices.get_mut(&node) else {
        return Ok(());
    };
    let Some(s) = dev.surfaces.get_mut(&crtc) else {
        return Ok(());
    };
    let info = dev
        .drm
        .device()
        .get_connector(s.connector, false)
        .map_err(|e| format!("reading the connector: {e}"))?;
    let Some(mode) = pick_mode(&info, want) else {
        return Err("the connector offers no modes".into());
    };
    let wl = WlMode::from(mode);
    if output.current_mode() == Some(wl) {
        return Ok(());
    }
    let render_with = dev.render_node.unwrap_or(primary);
    let mut r = gpus
        .single_renderer(&render_with)
        .map_err(|e| format!("renderer: {e}"))?;
    let res = if render_with == primary {
        let gles: &mut GlesRenderer = r.as_mut();
        s.drm_output
            .use_mode::<_, RotElement<GlesRenderer>>(
                mode,
                gles,
                &DrmOutputRenderElements::default(),
            )
            .map_err(|e| e.to_string())
    } else {
        s.drm_output
            .use_mode::<_, RotElement<Multi<'_>>>(mode, &mut r, &DrmOutputRenderElements::default())
            .map_err(|e| e.to_string())
    };
    drop(r);
    match res {
        Ok(()) => {
            apply_gamma(&dev.drm, s);
            output.change_current_state(Some(wl), None, None, None);
            info!(output = %output.name(), "mode changed");
            rot.output_changed(output);
            Ok(())
        }
        Err(e) => Err(format!("mode change failed: {e}")),
    }
}

/// Switch outputs on or off by name to match their settings (reload,
/// output management).
pub fn sync_enabled(rot: &mut Rot) {
    let nodes: Vec<DrmNode> = match &rot.backend {
        Backend::Udev(u) => u.devices.keys().copied().collect(),
        Backend::Winit(_) => return,
    };
    for n in nodes {
        scan_connectors(rot, n);
    }
}

fn vblank(rot: &mut Rot, node: DrmNode, crtc: crtc::Handle, meta: &mut Option<DrmEventMetadata>) {
    let Backend::Udev(u) = &mut rot.backend else {
        return;
    };
    let Some(s) = u
        .devices
        .get_mut(&node)
        .and_then(|d| d.surfaces.get_mut(&crtc))
    else {
        return;
    };
    let output = s.output.clone();
    let refresh = refresh_interval(&output);
    match s.drm_output.frame_submitted() {
        Ok(Some(Some(mut fb))) => {
            let (time, flags) = match meta.as_ref().map(|m| m.time) {
                Some(DrmEventTime::Monotonic(t)) if !t.is_zero() => (
                    t.into(),
                    wp_presentation_feedback::Kind::Vsync
                        | wp_presentation_feedback::Kind::HwClock
                        | wp_presentation_feedback::Kind::HwCompletion,
                ),
                _ => (rot.c.clock.now(), wp_presentation_feedback::Kind::Vsync),
            };
            let seq = meta.as_ref().map_or(0, |m| u64::from(m.sequence));
            fb.presented(time, Refresh::fixed(refresh), seq, flags);
        }
        Ok(_) => {}
        Err(e) => debug!(error = %e, "frame_submitted"),
    }
    rot.frame_finished(&output);
}

/// What one render pass did.
enum Pass {
    /// A frame was queued; the vblank finishes it.
    Queued,
    /// Nothing changed; finish after an estimated frame.
    Empty,
    Failed(String),
}

/// Render `output`'s elements with `r` and queue the frame.
fn draw<R>(
    c: &mut Core,
    s: &mut Surface,
    r: &mut R,
    out: &mut Vec<RotElement<R>>,
    output: &Output,
) -> Pass
where
    R: RotRenderer + Bind<Dmabuf>,
    R::Error: Send + Sync + 'static,
{
    let clear = crate::render::output_elements(c, r, output, true, out);
    let (empty, states) = match s
        .drm_output
        .render_frame(r, out, clear, FrameFlags::DEFAULT)
    {
        Ok(res) => (res.is_empty, res.states),
        Err(e) => {
            out.clear();
            return Pass::Failed(format!("rendering: {e}"));
        }
    };
    out.clear();
    c.after_render(output, &states, s.feedback.as_ref());
    if empty {
        return Pass::Empty;
    }
    let fb = take_feedback(c, output, &states);
    match s.drm_output.queue_frame(Some(fb)) {
        Ok(()) => Pass::Queued,
        Err(e) => Pass::Failed(format!("queueing frame: {e}")),
    }
}

pub fn render(rot: &mut Rot, output: &Output) {
    let refresh = refresh_interval(output);
    let Rot { backend, c } = rot;
    let Backend::Udev(u) = backend else { return };
    if !u.session.is_active() {
        // Resumed with a full redraw on ActivateSession.
        return;
    }
    let primary = u.primary;
    let Some((node, crtc)) = u.locate(output) else {
        return;
    };
    let UdevData { gpus, devices, .. } = &mut **u;
    let Some(dev) = devices.get_mut(&node) else {
        return;
    };
    let Some(s) = dev.surfaces.get_mut(&crtc) else {
        return;
    };
    update_sync_modes(c, s, output);
    let render_with = dev.render_node.unwrap_or(primary);
    let locked_frame = c.lock.is_locked();
    let pass = if render_with == primary {
        match gpus.single_renderer(&primary) {
            Ok(mut mr) => {
                let gles: &mut GlesRenderer = mr.as_mut();
                let mut els = std::mem::take(&mut c.elements);
                let pass = draw(c, s, gles, &mut els, output);
                c.elements = els;
                crate::capture::serve(c, gles, output, !matches!(pass, Pass::Empty));
                pass
            }
            Err(e) => Pass::Failed(format!("renderer: {e}")),
        }
    } else {
        let format = s.drm_output.format();
        let pass = match gpus.renderer(&primary, &render_with, format) {
            Ok(mut mr) => {
                let mut els = Vec::with_capacity(c.elements.capacity());
                draw(c, s, &mut mr, &mut els, output)
            }
            Err(e) => Pass::Failed(format!("renderer: {e}")),
        };
        // Captures render on the primary GPU (offscreen).
        if let Ok(mut mr) = gpus.single_renderer(&primary) {
            crate::capture::serve(c, mr.as_mut(), output, !matches!(pass, Pass::Empty));
        }
        pass
    };
    let retry = match pass {
        Pass::Queued | Pass::Empty => {
            s.failures = 0;
            if locked_frame {
                c.lock.rendered(output);
            }
            // An empty frame: nothing changed, estimate the vblank.
            matches!(pass, Pass::Empty).then_some(refresh)
        }
        Pass::Failed(e) => {
            s.failures += 1;
            if s.failures == 1 {
                warn!(output = %output.name(), error = %e, "frame failed; retrying");
            }
            if s.failures == RESET_AFTER_FAILURES {
                // Typically another DRM master changed the CRTC routing
                // while we were away: start from a clean device state.
                warn!(output = %output.name(), "frames keep failing; resetting the DRM state");
                if let Err(e) = dev.drm.device_mut().reset_state() {
                    warn!(error = %e, "DRM state reset failed");
                }
                for s in dev.surfaces.values() {
                    s.drm_output.reset_buffers();
                }
            }
            Some(Duration::from_millis(100))
        }
    };

    match retry {
        Some(after) => {
            // Errors must not spin: ask for another frame after the delay.
            if after > refresh
                && let Some(e) = rot.c.outputs.iter_mut().find(|e| &e.output == output)
            {
                e.redraw.needed = true;
            }
            finish_after(rot, output, after);
        }
        None => {
            if let Some(e) = rot.c.outputs.iter_mut().find(|e| &e.output == output) {
                e.redraw.in_flight = true;
            }
        }
    }
}

/// Adaptive sync per `[[output]] vrr`, and the tearing decision.
fn update_sync_modes(c: &Core, s: &mut Surface, output: &Output) {
    let oid = c.output_id(output);
    let top = c.frames.iter().rev().find(|f| Some(f.output) == oid);
    let fullscreen = top.is_some_and(|f| f.fullscreen);
    let mode = c
        .outputs
        .iter()
        .find(|e| &e.output == output)
        .map(|e| e.vrr)
        .unwrap_or_default();
    let want = super::want_vrr(mode, fullscreen) && s.vrr_capable;
    s.drm_output.with_compositor(|comp| {
        if comp.vrr_enabled() != want
            && let Err(e) = comp.use_vrr(want)
        {
            debug!(output = %output.name(), error = %e, "VRR switch");
        }
    });
    let wants_tear = fullscreen
        && top
            .and_then(|f| c.windows.get(&f.id))
            .and_then(|w| {
                use smithay::wayland::seat::WaylandFocus;
                w.wl_surface()
            })
            .is_some_and(|s| crate::tearing::wants_tearing(&s));
    let tear = super::tearing_allowed(c.config.raw.general.allow_tearing, fullscreen, wants_tear);
    if tear != s.tearing {
        s.tearing = tear;
        // ROT-GAP(wm-tearing-async): Smithay's DrmCompositor (0.7 and git
        // master) has no async page flips — upstream PRs #1335/#1948/#2276
        // are unmerged — so an allowed tearing request is recorded but the
        // frame is still presented with vsync.
        debug!(output = %output.name(), tear, "tearing requested by the fullscreen window (presented vsynced)");
    }
}

/// Render and scan-out dmabuf feedback for one output: the render tranche
/// prefers the primary GPU (and the output's own GPU for sampling); the
/// scan-out tranche lists formats the CRTC's planes accept that the
/// renderers can also sample (so a fallback always exists).
fn output_feedback(
    gpus: &mut GpuManager<Api>,
    primary: DrmNode,
    render_node: Option<DrmNode>,
    scanout_node: DrmNode,
    surface: &smithay::backend::drm::DrmSurface,
) -> Option<SurfaceFeedback> {
    let primary_formats = gpus.single_renderer(&primary).ok()?.dmabuf_formats();
    let own_formats = match render_node.filter(|n| *n != primary) {
        Some(n) => gpus.single_renderer(&n).ok()?.dmabuf_formats(),
        None => FormatSet::default(),
    };
    let all: FormatSet = primary_formats
        .iter()
        .chain(own_formats.iter())
        .copied()
        .collect();
    let planes = surface.planes().clone();
    let scanout_formats: FormatSet = surface
        .plane_info()
        .formats
        .iter()
        .copied()
        .chain(planes.overlay.into_iter().flat_map(|p| p.formats))
        .collect::<FormatSet>()
        .intersection(&all)
        .copied()
        .collect();
    let builder = DmabufFeedbackBuilder::new(primary.dev_id(), primary_formats);
    let render = match render_node.filter(|n| *n != primary) {
        Some(n) => builder
            .clone()
            .add_preference_tranche(
                n.dev_id(),
                TrancheFlags::Sampling,
                own_formats.clone(),
                3..=6,
            )
            .build()
            .ok()?,
        None => builder.clone().build().ok()?,
    };
    let mut scanout = builder.add_preference_tranche(
        surface.device_fd().dev_id().ok()?,
        TrancheFlags::Scanout,
        scanout_formats,
        4..=6,
    );
    if render_node.is_some_and(|n| n != primary) {
        scanout = scanout.add_preference_tranche(
            scanout_node.dev_id(),
            TrancheFlags::Sampling,
            own_formats,
            4..=6,
        );
    }
    Some(SurfaceFeedback {
        render,
        scanout: scanout.build().ok()?,
    })
}

/// DPMS: blank every CRTC (planes off, CRTC inactive) or re-enable them
/// with a full redraw on the next frame.
pub fn set_power(rot: &mut Rot, on: bool) {
    let Backend::Udev(u) = &mut rot.backend else {
        return;
    };
    for d in u.devices.values_mut() {
        for s in d.surfaces.values_mut() {
            if on {
                s.drm_output.reset_buffers();
                apply_gamma(&d.drm, s);
            } else if let Err(e) = s.drm_output.with_compositor(|c| c.surface().clear()) {
                warn!(output = %s.output.name(), error = %e, "power off");
            }
        }
    }
    if on {
        for e in &mut rot.c.outputs {
            e.redraw.in_flight = false;
            if let Some(t) = e.redraw.timer.take() {
                rot.c.handle.remove(t);
            }
        }
    }
}

/// Entries per channel of an output's gamma ramp (0 = no gamma support).
pub fn gamma_size(rot: &Rot, output: &Output) -> u32 {
    let Backend::Udev(u) = &rot.backend else {
        return 0;
    };
    let Some((node, crtc)) = u.locate(output) else {
        return 0;
    };
    u.devices
        .get(&node)
        .and_then(|d| d.drm.device().get_crtc(crtc).ok())
        .map_or(0, |i| i.gamma_length())
}

/// Set (`Some`: red, green, blue concatenated, `gamma_size` each) or
/// reset (`None`) an output's gamma ramp.
pub fn set_gamma(rot: &mut Rot, output: &Output, ramp: Option<Vec<u16>>) -> Result<(), String> {
    let Backend::Udev(u) = &mut rot.backend else {
        return Err("no gamma on the nested backend".into());
    };
    let Some((dev, crtc)) = u.surface_mut(output) else {
        return Err("output not driven".into());
    };
    let Some(s) = dev.surfaces.get_mut(&crtc) else {
        return Err("output not driven".into());
    };
    s.gamma = ramp;
    set_ramp(&dev.drm, s)
}

fn apply_gamma(drm: &DrmOutputManager<Alloc, Exporter, Feedback, DrmDeviceFd>, s: &Surface) {
    if s.gamma.is_some()
        && let Err(e) = set_ramp(drm, s)
    {
        debug!(output = %s.output.name(), error = %e, "re-applying gamma");
    }
}

fn set_ramp(
    drm: &DrmOutputManager<Alloc, Exporter, Feedback, DrmDeviceFd>,
    s: &Surface,
) -> Result<(), String> {
    let dev = drm.device();
    let crtc = s.drm_output.crtc();
    let n = dev
        .get_crtc(crtc)
        .map_err(|e| e.to_string())?
        .gamma_length() as usize;
    if n == 0 {
        return Err("the CRTC has no gamma ramp".into());
    }
    let linear;
    let ramp: &[u16] = match &s.gamma {
        Some(r) if r.len() == 3 * n => r,
        Some(_) => return Err("gamma ramp size mismatch".into()),
        None => {
            linear = crate::gamma::linear_ramp(n);
            &linear
        }
    };
    let (red, rest) = ramp.split_at_checked(n).ok_or("gamma ramp size mismatch")?;
    let (green, blue) = rest.split_at_checked(n).ok_or("gamma ramp size mismatch")?;
    dev.set_gamma(crtc, red, green, blue)
        .map_err(|e| format!("setting gamma: {e}"))
}
