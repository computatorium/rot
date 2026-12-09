//! DRM/KMS backend: libseat session, udev hotplug, libinput, one GBM/EGL
//! GLES renderer on the primary GPU and a `DrmCompositor` per output
//! (damage-tracked; planes and direct scan-out where the hardware allows).
//!
//! Failure policy: a device, connector or commit that fails is logged and
//! skipped or retried; it never takes the session down.
//!
//! Gaming path: every output gets dmabuf feedback with a scan-out tranche
//! (formats its planes can display), so fullscreen clients that allocate
//! from it are put on the primary plane directly by `DrmCompositor` (no
//! composition copy). Explicit sync (linux-drm-syncobj-v1) is offered when
//! the GPU supports syncobj eventfds; implicit-sync dmabufs are waited for
//! with a blocker instead of stalling the renderer. VRR follows
//! `[[output]] vrr`. The cursor goes to the hardware cursor plane when the
//! driver offers one.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use smithay::backend::allocator::Fourcc;
use smithay::backend::allocator::format::FormatSet;
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::drm::compositor::FrameFlags;
use smithay::backend::drm::exporter::gbm::GbmFramebufferExporter;
use smithay::backend::drm::output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements};
use smithay::backend::drm::{
    DrmDevice, DrmDeviceFd, DrmEvent, DrmEventMetadata, DrmEventTime, DrmNode, NodeType,
};
use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
use smithay::backend::input::InputEvent;
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::{ImportDma, ImportMemWl};
use smithay::backend::session::libseat::{LibSeatSession, LibSeatSessionNotifier};
use smithay::backend::session::{Event as SessionEvent, Session};
use smithay::backend::udev::{UdevBackend, UdevEvent, all_gpus, primary_gpu};
use smithay::desktop::utils::OutputPresentationFeedback;
use smithay::output::{Mode as WlMode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::calloop::{EventLoop, RegistrationToken};
use smithay::reexports::drm::Device as _;
use smithay::reexports::drm::control::{Device as _, ModeTypeFlags, connector, crtc};
use smithay::reexports::input::{self as libinput, DeviceCapability, Libinput};
use smithay::reexports::rustix::fs::OFlags;
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::utils::DeviceFd;
use smithay::wayland::dmabuf::{DmabufFeedbackBuilder, DmabufState};
use smithay::wayland::presentation::Refresh;
use tracing::{debug, error, info, warn};

use super::{Backend, SurfaceFeedback, finish_after, refresh_interval, take_feedback};
use crate::config::{AccelProfile, ModeSpec, Pointer};
use crate::render::RotElement;
use crate::state::Rot;

const COLOR_FORMATS: &[Fourcc] = &[Fourcc::Argb8888, Fourcc::Abgr8888];

type Alloc = GbmAllocator<DrmDeviceFd>;
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;
type Feedback = Option<OutputPresentationFeedback>;

struct Surface {
    output: Output,
    connector: connector::Handle,
    drm_output: DrmOutput<Alloc, Exporter, Feedback, DrmDeviceFd>,
    global: GlobalId,
    /// Suppresses repeated error logs while an output keeps failing.
    failing: bool,
    feedback: Option<SurfaceFeedback>,
    /// The connector can switch adaptive sync without a modeset.
    vrr_capable: bool,
    /// Last tearing decision (for logging changes only).
    tearing: bool,
}

struct Gpu {
    node: DrmNode,
    drm: DrmOutputManager<Alloc, Exporter, Feedback, DrmDeviceFd>,
    renderer: GlesRenderer,
    render_node: DrmNode,
    surfaces: HashMap<crtc::Handle, Surface>,
    token: RegistrationToken,
}

pub struct UdevData {
    session: LibSeatSession,
    /// Render node of the primary GPU.
    primary: DrmNode,
    gpu: Option<Gpu>,
    libinput: Libinput,
    devices: Vec<libinput::Device>,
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

    pub fn renderer(&mut self) -> Option<&mut GlesRenderer> {
        self.gpu.as_mut().map(|g| &mut g.renderer)
    }

    pub fn set_leds(&mut self, leds: smithay::input::keyboard::LedState) {
        for d in &mut self.devices {
            if d.has_capability(DeviceCapability::Keyboard) {
                d.led_update(leds.into());
            }
        }
    }

    pub fn configure_devices(&mut self, p: &Pointer) {
        for d in &mut self.devices {
            configure_device(d, p);
        }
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
    let libinput =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    let data = UdevData {
        session,
        primary,
        gpu: None,
        libinput,
        devices: Vec::new(),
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
                        u.devices.push(device.clone());
                    }
                    InputEvent::DeviceRemoved { device } => u.devices.retain(|d| d != device),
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
                    if let Some(g) = &mut u.gpu {
                        g.drm.pause();
                    }
                }
            }
            SessionEvent::ActivateSession => {
                info!("session resumed");
                if let Backend::Udev(u) = &mut rot.backend {
                    if u.libinput.resume().is_err() {
                        error!("libinput resume failed");
                    }
                    if let Some(g) = &mut u.gpu
                        && let Err(e) = g.drm.activate(false)
                    {
                        error!(error = %e, "DRM activate failed");
                    }
                }
                // Frames in flight were lost with the VT.
                for e in &mut rot.c.outputs {
                    e.redraw.in_flight = false;
                    if let Some(t) = e.redraw.timer.take() {
                        rot.c.handle.remove(t);
                    }
                }
                if let Backend::Udev(_) = rot.backend {
                    scan_connectors(rot);
                }
                rot.queue_redraw_all();
            }
        })
        .map_err(|e| anyhow!("{e}"))?;

    let udev = UdevBackend::new(&seat).context("udev")?;
    let devices: Vec<(libc::dev_t, std::path::PathBuf)> = udev
        .device_list()
        .map(|(d, p)| (d, p.to_path_buf()))
        .collect();
    for (dev, path) in devices {
        if let Err(e) = device_added(rot, dev, &path) {
            warn!(device = %path.display(), error = %format!("{e:#}"), "skipping DRM device");
        }
    }
    let Backend::Udev(u) = &rot.backend else {
        unreachable!()
    };
    if u.gpu.is_none() {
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
                if is_ours(rot, device_id) {
                    scan_connectors(rot);
                }
            }
            UdevEvent::Removed { device_id } => {
                if is_ours(rot, device_id) {
                    device_removed(rot);
                }
            }
        })
        .map_err(|e| anyhow!("{e}"))?;
    Ok(())
}

fn is_ours(rot: &Rot, dev: libc::dev_t) -> bool {
    matches!(&rot.backend, Backend::Udev(u) if u.gpu.as_ref().is_some_and(|g| g.node.dev_id() == dev))
}

fn device_added(rot: &mut Rot, dev: libc::dev_t, path: &Path) -> Result<()> {
    let Backend::Udev(u) = &mut rot.backend else {
        return Ok(());
    };
    let node = DrmNode::from_dev_id(dev)?;
    let same_gpu = node.node_with_type(NodeType::Render).and_then(Result::ok) == Some(u.primary)
        || node == u.primary;
    if !same_gpu {
        // ROT-GAP(wm-multi-gpu): outputs on secondary GPUs (render on the
        // primary, copy via Smithay's GpuManager/MultiRenderer) are not
        // driven; only the primary GPU's connectors light up.
        info!(device = %path.display(), "not the primary GPU; its outputs are not driven in this version");
        return Ok(());
    }
    if u.gpu.is_some() {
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
    if rot.c.syncobj.is_none() && smithay::wayland::drm_syncobj::supports_syncobj_eventfd(&fd) {
        rot.c.syncobj = Some(
            smithay::wayland::drm_syncobj::DrmSyncobjState::new_with_filter::<Rot, _>(
                &rot.c.dh,
                fd.clone(),
                |_| true,
            ),
        );
        info!("explicit sync (linux-drm-syncobj-v1) enabled");
    }
    let gbm = GbmDevice::new(fd).context("GBM device")?;
    // SAFETY: the GBM device outlives the display (both are owned by Gpu
    // / the renderer and dropped together).
    let display = unsafe { EGLDisplay::new(gbm.clone()) }.context("EGL display")?;
    let render_node = EGLDevice::device_for_display(&display)
        .ok()
        .and_then(|d| d.try_get_render_node().ok().flatten())
        .unwrap_or(node);
    let ctx = EGLContext::new(&display).context("EGL context")?;
    // SAFETY: the context is current-able on this thread only; the
    // renderer is used exclusively from the event-loop thread.
    let renderer = unsafe { GlesRenderer::new(ctx) }.context("GLES renderer")?;

    let render_formats: FormatSet = renderer.egl_context().dmabuf_render_formats().clone();
    let allocator = GbmAllocator::new(
        gbm.clone(),
        GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
    );
    let exporter = GbmFramebufferExporter::new(gbm.clone(), Some(render_node));
    let manager = DrmOutputManager::new(
        drm,
        allocator,
        exporter,
        Some(gbm),
        COLOR_FORMATS.iter().copied(),
        render_formats,
    );

    // Client buffer formats and the dmabuf global.
    rot.c.shm_state.update_formats(renderer.shm_formats());
    let dmabuf_formats = renderer.dmabuf_formats();
    if rot.c.dmabuf.is_none() {
        let fb = DmabufFeedbackBuilder::new(render_node.dev_id(), dmabuf_formats)
            .build()
            .context("dmabuf feedback")?;
        let mut st = DmabufState::new();
        let global = st.create_global_with_default_feedback::<Rot>(&rot.c.dh, &fb);
        rot.c.dmabuf = Some((st, global));
    }

    let token = rot
        .c
        .handle
        .insert_source(notifier, move |event, meta, rot| match event {
            DrmEvent::VBlank(crtc) => vblank(rot, crtc, meta),
            DrmEvent::Error(e) => warn!(error = %e, "DRM event error"),
        })
        .map_err(|e| anyhow!("{e}"))?;
    let Backend::Udev(u) = &mut rot.backend else {
        return Ok(());
    };
    u.gpu = Some(Gpu {
        node,
        drm: manager,
        renderer,
        render_node,
        surfaces: HashMap::new(),
        token,
    });
    info!(device = %path.display(), render = %render_node, "GPU ready");
    scan_connectors(rot);
    Ok(())
}

fn device_removed(rot: &mut Rot) {
    let Backend::Udev(u) = &mut rot.backend else {
        return;
    };
    let Some(gpu) = u.gpu.take() else { return };
    rot.c.handle.remove(gpu.token);
    let outputs: Vec<Output> = gpu.surfaces.values().map(|s| s.output.clone()).collect();
    for s in gpu.surfaces.values() {
        rot.c.dh.remove_global::<Rot>(s.global.clone());
    }
    drop(gpu);
    for o in outputs {
        rot.remove_output(&o);
    }
    error!("primary GPU removed; no outputs remain");
}

fn pick_mode(
    info: &connector::Info,
    want: Option<ModeSpec>,
) -> Option<smithay::reexports::drm::control::Mode> {
    let modes = info.modes();
    if let Some(w) = want {
        let mut matching: Vec<_> = modes
            .iter()
            .filter(|m| {
                let (x, y) = m.size();
                x == w.width && y == w.height
            })
            .collect();
        if let Some(hz) = w.refresh {
            matching.sort_by(|a, b| {
                (f64::from(a.vrefresh()) - hz)
                    .abs()
                    .total_cmp(&(f64::from(b.vrefresh()) - hz).abs())
            });
        } else {
            matching.sort_by_key(|m| std::cmp::Reverse(m.vrefresh()));
        }
        if let Some(m) = matching.first() {
            return Some(**m);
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

/// Compare connector state with what we drive; add and remove outputs.
fn scan_connectors(rot: &mut Rot) {
    let Backend::Udev(u) = &mut rot.backend else {
        return;
    };
    let Some(gpu) = &mut u.gpu else { return };
    let dev = gpu.drm.device();
    let Ok(res) = dev.resource_handles() else {
        warn!("could not read DRM resources");
        return;
    };
    let mut connected = Vec::new();
    let mut gone = Vec::new();
    for &conn in res.connectors() {
        let Ok(info) = dev.get_connector(conn, true) else {
            continue;
        };
        let is_on = info.state() == connector::State::Connected;
        let driven = gpu
            .surfaces
            .iter()
            .find(|(_, s)| s.connector == conn)
            .map(|(c, _)| *c);
        match (is_on, driven) {
            (true, None) => connected.push(info),
            (false, Some(crtc)) => gone.push(crtc),
            _ => {}
        }
    }
    let mut removed = Vec::new();
    for crtc in gone {
        if let Some(s) = gpu.surfaces.remove(&crtc) {
            rot.c.dh.remove_global::<Rot>(s.global.clone());
            removed.push(s.output.clone());
        }
    }
    for o in removed {
        rot.remove_output(&o);
    }
    for info in connected {
        if let Err(e) = connect(rot, &info) {
            warn!(connector = %connector_name(&info), error = %format!("{e:#}"), "output not enabled");
        }
    }
}

fn connect(rot: &mut Rot, info: &connector::Info) -> Result<()> {
    let name = connector_name(info);
    let want = rot.c.output_settings(&name).mode;
    let Backend::Udev(u) = &mut rot.backend else {
        return Ok(());
    };
    let Some(gpu) = &mut u.gpu else { return Ok(()) };
    let dev = gpu.drm.device();
    let res = dev.resource_handles()?;
    // A CRTC no other output uses that an encoder of this connector reaches.
    let used: Vec<crtc::Handle> = gpu.surfaces.keys().copied().collect();
    let crtc = info
        .encoders()
        .iter()
        .filter_map(|e| dev.get_encoder(*e).ok())
        .flat_map(|e| res.filter_crtcs(e.possible_crtcs()))
        .find(|c| !used.contains(c))
        .context("no free CRTC")?;
    let mode = pick_mode(info, want).context("connector offers no modes")?;
    let wl_mode = WlMode::from(mode);
    // Overlay planes are unreliable on the NVIDIA driver; keep primary and
    // cursor planes only there.
    let planes = match (dev.planes(&crtc), dev.get_driver()) {
        (Ok(mut p), Ok(d)) => {
            if d.name().to_string_lossy().to_lowercase().contains("nvidia") {
                p.overlay.clear();
            }
            Some(p)
        }
        _ => None,
    };
    let (mm_w, mm_h) = info.size().unwrap_or((0, 0));
    let output = Output::new(
        name.clone(),
        PhysicalProperties {
            size: (mm_w as i32, mm_h as i32).into(),
            subpixel: Subpixel::Unknown,
            make: "Unknown".into(),
            model: name.clone(),
        },
    );
    for m in info.modes() {
        output.add_mode(WlMode::from(*m));
    }
    output.set_preferred(wl_mode);
    output.change_current_state(Some(wl_mode), None, None, None);
    let global = output.create_global::<Rot>(&rot.c.dh);
    let drm_output = gpu
        .drm
        .initialize_output::<_, RotElement>(
            crtc,
            mode,
            &[info.handle()],
            &output,
            planes,
            &mut gpu.renderer,
            &DrmOutputRenderElements::default(),
        )
        .map_err(|e| {
            rot.c.dh.remove_global::<Rot>(global.clone());
            anyhow!("{e}")
        })?;
    let feedback = drm_output
        .with_compositor(|comp| output_feedback(&gpu.renderer, gpu.render_node, comp.surface()));
    let vrr_capable = drm_output.with_compositor(|comp| {
        matches!(
            comp.vrr_supported(info.handle()),
            Ok(smithay::backend::drm::VrrSupport::Supported)
        )
    });
    gpu.surfaces.insert(
        crtc,
        Surface {
            output: output.clone(),
            connector: info.handle(),
            drm_output,
            global,
            failing: false,
            feedback,
            vrr_capable,
            tearing: false,
        },
    );
    info!(output = %name, mode = %format!("{}x{}@{}", wl_mode.size.w, wl_mode.size.h, mode.vrefresh()), "connector enabled");
    rot.add_output(output);
    Ok(())
}

/// Switch mode on reload if `[[output]] mode` asks for a different one.
pub fn apply_mode(rot: &mut Rot, output: &Output, want: Option<ModeSpec>) -> Result<(), String> {
    let Backend::Udev(u) = &mut rot.backend else {
        return Ok(());
    };
    let Some(gpu) = &mut u.gpu else {
        return Ok(());
    };
    let Some(s) = gpu.surfaces.values_mut().find(|s| &s.output == output) else {
        return Ok(());
    };
    let info = gpu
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
    match s.drm_output.use_mode::<_, RotElement>(
        mode,
        &mut gpu.renderer,
        &DrmOutputRenderElements::default(),
    ) {
        Ok(()) => {
            output.change_current_state(Some(wl), None, None, None);
            info!(output = %output.name(), "mode changed");
            rot.output_changed(output);
            Ok(())
        }
        Err(e) => Err(format!("mode change failed: {e}")),
    }
}

fn vblank(rot: &mut Rot, crtc: crtc::Handle, meta: &mut Option<DrmEventMetadata>) {
    let Backend::Udev(u) = &mut rot.backend else {
        return;
    };
    let Some(gpu) = &mut u.gpu else { return };
    let Some(s) = gpu.surfaces.get_mut(&crtc) else {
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

pub fn render(rot: &mut Rot, output: &Output) {
    let refresh = refresh_interval(output);
    let Rot { backend, c } = rot;
    let Backend::Udev(u) = backend else { return };
    if !u.session.is_active() {
        // Resumed with a full redraw on ActivateSession.
        return;
    }
    let Some(gpu) = &mut u.gpu else { return };
    let Some(s) = gpu.surfaces.values_mut().find(|s| &s.output == output) else {
        return;
    };
    // Adaptive sync per `[[output]] vrr`.
    let oid = c.output_id(output);
    let fullscreen = c
        .frames
        .iter()
        .rev()
        .find(|f| Some(f.output) == oid)
        .is_some_and(|f| f.fullscreen);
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
        && c.frames
            .iter()
            .rev()
            .find(|f| Some(f.output) == oid)
            .and_then(|f| c.windows.get(&f.id))
            .and_then(|w| {
                use smithay::wayland::seat::WaylandFocus;
                w.wl_surface()
            })
            .is_some_and(|s| crate::tearing::wants_tearing(&s));
    let tear = super::tearing_allowed(c.config.raw.general.allow_tearing, fullscreen, wants_tear);
    if tear != s.tearing {
        s.tearing = tear;
        // ROT-GAP(wm-tearing-async): Smithay 0.7's DrmCompositor has no
        // async page flips, so an allowed tearing request is recorded but
        // the frame is still presented with vsync.
        debug!(output = %output.name(), tear, "tearing requested by the fullscreen window (presented vsynced)");
    }
    let clear = crate::render::output_elements(c, &mut gpu.renderer, output, true);
    let result =
        s.drm_output
            .render_frame(&mut gpu.renderer, &c.elements, clear, FrameFlags::DEFAULT);
    let retry = match result {
        Ok(r) => {
            let empty = r.is_empty;
            let locked_frame = c.lock.is_locked();
            c.after_render(output, &r.states, s.feedback.as_ref());
            let queued = if empty {
                None
            } else {
                let fb = take_feedback(c, output, &r.states);
                Some(s.drm_output.queue_frame(Some(fb)))
            };
            c.elements.clear();
            crate::screencopy::serve(c, &mut gpu.renderer, output, !empty);
            match queued {
                None => {
                    s.failing = false;
                    if locked_frame {
                        c.lock.rendered(output);
                    }
                    Some(refresh) // nothing changed: estimate the vblank
                }
                Some(Ok(())) => {
                    s.failing = false;
                    if locked_frame {
                        c.lock.rendered(output);
                    }
                    None // wait for the real vblank
                }
                Some(Err(e)) => {
                    if !s.failing {
                        warn!(output = %output.name(), error = %e, "queueing frame failed; retrying");
                    }
                    s.failing = true;
                    Some(Duration::from_millis(100))
                }
            }
        }
        Err(e) => {
            c.elements.clear();
            if !s.failing {
                warn!(output = %output.name(), error = %e, "rendering failed; retrying");
            }
            s.failing = true;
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

/// Render and scan-out dmabuf feedback for one output: the scan-out
/// tranche lists formats the CRTC's primary and overlay planes accept
/// that the renderer can also sample (so a fallback always exists).
fn output_feedback(
    renderer: &GlesRenderer,
    render_node: DrmNode,
    surface: &smithay::backend::drm::DrmSurface,
) -> Option<SurfaceFeedback> {
    use smithay::reexports::wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags;
    let render_formats = renderer.dmabuf_formats();
    let planes = surface.planes().clone();
    let scanout_formats: FormatSet = surface
        .plane_info()
        .formats
        .iter()
        .copied()
        .chain(planes.overlay.into_iter().flat_map(|p| p.formats))
        .collect::<FormatSet>()
        .intersection(&render_formats)
        .copied()
        .collect();
    let builder = DmabufFeedbackBuilder::new(render_node.dev_id(), render_formats.clone());
    let render = builder.clone().build().ok()?;
    let scanout_dev = surface.device_fd().dev_id().ok()?;
    let scanout = builder
        .add_preference_tranche(scanout_dev, Some(TrancheFlags::Scanout), scanout_formats)
        .build()
        .ok()?;
    Some(SurfaceFeedback { render, scanout })
}

/// DPMS: blank every CRTC (planes off, CRTC inactive) or re-enable them
/// with a full redraw on the next frame.
pub fn set_power(rot: &mut Rot, on: bool) {
    let Backend::Udev(u) = &mut rot.backend else {
        return;
    };
    let Some(gpu) = &mut u.gpu else { return };
    for s in gpu.surfaces.values_mut() {
        if on {
            s.drm_output.reset_buffers();
        } else if let Err(e) = s.drm_output.with_compositor(|c| c.surface().clear()) {
            warn!(output = %s.output.name(), error = %e, "power off");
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
