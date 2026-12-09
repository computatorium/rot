//! Backends: DRM/KMS on a VT ([`udev`], default) and a nested window for
//! development ([`winit`], `--nested`). Both render with one
//! `GlesRenderer`, so render elements are shared.

pub mod udev;
pub mod winit;

use std::time::Duration;

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::renderer::ImportDma;
use smithay::backend::renderer::element::RenderElementStates;
use smithay::desktop::layer_map_for_output;
use smithay::desktop::utils::{
    OutputPresentationFeedback, surface_presentation_feedback_flags_from_states,
    surface_primary_scanout_output,
};
use smithay::output::Output;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::Transform;

use smithay::wayland::dmabuf::DmabufFeedback;

use crate::config::{OutputTransform, VrrMode};
use crate::state::{Core, Rot};

/// dmabuf feedback of one output: the plain render tranche and one that
/// prefers formats the output's planes can scan out directly.
#[derive(Clone, Debug)]
pub struct SurfaceFeedback {
    pub render: DmabufFeedback,
    pub scanout: DmabufFeedback,
}

/// Whether an output should run with adaptive sync this frame.
pub fn want_vrr(mode: VrrMode, fullscreen_shown: bool) -> bool {
    match mode {
        VrrMode::Off => false,
        VrrMode::On => true,
        VrrMode::Fullscreen => fullscreen_shown,
    }
}

/// Whether a frame may tear: the config allows it, a fullscreen window is
/// on top of the output and that window asked for async presentation
/// (wp-tearing-control-v1).
pub fn tearing_allowed(allow: bool, fullscreen_shown: bool, hint_async: bool) -> bool {
    allow && fullscreen_shown && hint_async
}

/// When to start the next frame after a vblank at `t0`: `render_delay`
/// before the following vblank, never in the past (0 = immediately).
pub fn render_at(refresh: Duration, render_delay: Duration) -> Duration {
    if render_delay.is_zero() || render_delay >= refresh {
        Duration::ZERO
    } else {
        refresh - render_delay
    }
}

pub enum Backend {
    Udev(Box<udev::UdevData>),
    Winit(Box<winit::WinitData>),
}

impl Backend {
    pub fn seat_name(&self) -> String {
        match self {
            Backend::Udev(u) => u.seat_name(),
            Backend::Winit(_) => "seat0".into(),
        }
    }

    pub fn change_vt(&mut self, vt: i32) {
        if let Backend::Udev(u) = self {
            u.change_vt(vt);
        }
    }

    /// Test-import a client dmabuf with the renderer.
    pub fn import_dmabuf(&mut self, dmabuf: &Dmabuf) -> bool {
        match self {
            Backend::Udev(u) => u.import_dmabuf(dmabuf),
            Backend::Winit(w) => w.backend.renderer().import_dmabuf(dmabuf, None).is_ok(),
        }
    }

    /// Run `f` with the GLES renderer of the primary GPU.
    pub fn with_renderer<T>(
        &mut self,
        f: impl FnOnce(&mut smithay::backend::renderer::gles::GlesRenderer) -> T,
    ) -> Option<T> {
        match self {
            Backend::Udev(u) => u.with_renderer(f),
            Backend::Winit(w) => Some(f(w.backend.renderer())),
        }
    }

    /// Import a committed buffer onto other GPUs early (multi-GPU only).
    pub fn early_import(&mut self, surface: &WlSurface) {
        if let Backend::Udev(u) = self {
            u.early_import(surface);
        }
    }
}

pub fn transform(t: OutputTransform) -> Transform {
    match t {
        OutputTransform::Normal => Transform::Normal,
        OutputTransform::R90 => Transform::_90,
        OutputTransform::R180 => Transform::_180,
        OutputTransform::R270 => Transform::_270,
        OutputTransform::Flipped => Transform::Flipped,
        OutputTransform::Flipped90 => Transform::Flipped90,
        OutputTransform::Flipped180 => Transform::Flipped180,
        OutputTransform::Flipped270 => Transform::Flipped270,
    }
}

/// Render one output with whichever backend is active.
pub fn render(rot: &mut Rot, output: &Output) {
    if rot.c.dpms_off {
        return;
    }
    match rot.backend {
        Backend::Udev(_) => udev::render(rot, output),
        Backend::Winit(_) => winit::render(rot, output),
    }
}

/// A connected display that is switched off (`[[output]] enable = false`
/// or by an output-management client): still listed as a disabled head so
/// it can be switched on again.
#[derive(Clone, Debug, PartialEq)]
pub struct OffHead {
    pub name: String,
    pub description: String,
    /// Physical size in mm.
    pub physical: (i32, i32),
    pub modes: Vec<crate::outman::ModeInfo>,
    pub preferred: Option<crate::outman::ModeInfo>,
}

/// Everything Rot sets on an output: from `[[output]]`, or a runtime
/// change by an output-management client (until the next reload).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputSettings {
    pub enabled: bool,
    pub mode: Option<crate::config::ModeSpec>,
    pub scale: f64,
    pub transform: Transform,
    pub position: Option<(i32, i32)>,
    pub vrr: VrrMode,
}

impl Core {
    /// Effective settings of the output named `name`.
    pub fn output_settings(&self, name: &str) -> OutputSettings {
        if let Some(s) = self.output_runtime.get(name) {
            return *s;
        }
        let cfg = self.config.output(name);
        OutputSettings {
            enabled: cfg.and_then(|(o, _)| o.enable).unwrap_or(true),
            mode: cfg.and_then(|(_, m)| *m),
            scale: cfg.and_then(|(o, _)| o.scale).unwrap_or(1.0),
            transform: cfg
                .and_then(|(o, _)| o.transform)
                .map(transform)
                .unwrap_or(Transform::Normal),
            position: cfg.and_then(|(o, _)| o.position),
            vrr: cfg.and_then(|(o, _)| o.vrr).unwrap_or_default(),
        }
    }
}

/// Apply the effective settings (config or runtime) to an output.
pub fn apply_output_config(rot: &mut Rot, output: &Output) {
    let s = rot.c.output_settings(&output.name());
    if let Err(e) = apply_output_settings(rot, output, &s) {
        tracing::warn!(output = %output.name(), "{e}");
    }
}

/// Apply settings: mode first (DRM only), then scale, transform and
/// position. Fails only if the mode could not be set.
pub fn apply_output_settings(
    rot: &mut Rot,
    output: &Output,
    s: &OutputSettings,
) -> Result<(), String> {
    let (scale, t, pos) = (s.scale, s.transform, s.position);
    if let Some(e) = rot.c.outputs.iter_mut().find(|e| &e.output == output) {
        e.vrr = s.vrr;
    }
    if let Backend::Udev(_) = rot.backend {
        udev::apply_mode(rot, output, s.mode)?;
    }
    let cur_scale = output.current_scale().fractional_scale();
    let cur_pos = rot
        .c
        .space
        .output_geometry(output)
        .map(|g| (g.loc.x, g.loc.y));
    // The nested window's transform is fixed by the host.
    let t = if matches!(rot.backend, Backend::Winit(_)) {
        output.current_transform()
    } else {
        t
    };
    if cur_scale != scale || output.current_transform() != t || (pos.is_some() && pos != cur_pos) {
        output.change_current_state(
            None,
            Some(t),
            Some(smithay::output::Scale::Fractional(scale)),
            pos.map(Into::into),
        );
        if let Some(p) = pos {
            rot.c.space.map_output(output, p);
        }
        rot.output_changed(output);
    }
    Ok(())
}

/// Entries per channel of `output`'s gamma ramp (0 = not supported).
pub fn gamma_size(rot: &Rot, output: &Output) -> u32 {
    match rot.backend {
        Backend::Udev(_) => udev::gamma_size(rot, output),
        Backend::Winit(_) => 0,
    }
}

/// Set or (`None`) reset `output`'s gamma ramp.
pub fn set_gamma(rot: &mut Rot, output: &Output, ramp: Option<Vec<u16>>) -> Result<(), String> {
    match rot.backend {
        Backend::Udev(_) => udev::set_gamma(rot, output, ramp),
        Backend::Winit(_) => Err("no gamma on the nested backend".into()),
    }
}

/// Switch outputs on or off to match their settings.
pub fn sync_enabled(rot: &mut Rot) {
    if let Backend::Udev(_) = rot.backend {
        udev::sync_enabled(rot);
    }
}

/// Keyboard LEDs (caps/num/scroll lock) on every physical keyboard.
pub fn set_leds(rot: &mut Rot, leds: smithay::input::keyboard::LedState) {
    if let Backend::Udev(u) = &mut rot.backend {
        u.set_leds(leds);
    }
}

/// DPMS: power outputs off (blank, CRTC inactive) or back on.
pub fn set_power(rot: &mut Rot, on: bool) {
    if let Backend::Udev(_) = rot.backend {
        udev::set_power(rot, on);
    }
}

pub fn apply_pointer_config(rot: &mut Rot) {
    if let Backend::Udev(u) = &mut rot.backend {
        let p = rot.c.config.raw.input.pointer.clone();
        u.configure_devices(&p);
    }
}

/// Presentation feedback for everything visible on `output`.
pub fn take_feedback(
    c: &Core,
    output: &Output,
    states: &RenderElementStates,
) -> OutputPresentationFeedback {
    let mut fb = OutputPresentationFeedback::new(output);
    let oid = c.output_id(output);
    for f in c.frames.iter().filter(|f| Some(f.output) == oid) {
        if let Some(w) = c.windows.get(&f.id) {
            w.take_presentation_feedback(&mut fb, surface_primary_scanout_output, |s, _| {
                surface_presentation_feedback_flags_from_states(s, None, states)
            });
        }
    }
    for l in layer_map_for_output(output).layers() {
        l.take_presentation_feedback(&mut fb, surface_primary_scanout_output, |s, _| {
            surface_presentation_feedback_flags_from_states(s, None, states)
        });
    }
    fb
}

/// Refresh interval of an output (60 Hz if unknown).
pub fn refresh_interval(output: &Output) -> Duration {
    output
        .current_mode()
        .filter(|m| m.refresh > 0)
        .map(|m| Duration::from_micros(1_000_000_000 / m.refresh as u64))
        .unwrap_or(Duration::from_micros(16_667))
}

/// Mark a frame in flight and finish it after `after` (estimated vblank
/// for empty frames, the nested backend, and retries after errors).
pub fn finish_after(rot: &mut Rot, output: &Output, after: Duration) {
    let o = output.clone();
    let token = rot
        .c
        .handle
        .insert_source(Timer::from_duration(after), move |_, _, rot| {
            rot.frame_finished(&o);
            TimeoutAction::Drop
        })
        .ok();
    if let Some(e) = rot.c.outputs.iter_mut().find(|e| &e.output == output) {
        e.redraw.in_flight = true;
        if let Some(old) = std::mem::replace(&mut e.redraw.timer, token) {
            rot.c.handle.remove(old);
        }
    }
}

impl Rot {
    /// A frame left the screen (vblank) or its estimate elapsed.
    pub fn frame_finished(&mut self, output: &Output) {
        self.send_frames(output);
        self.frame_done(output);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vrr_policy() {
        assert!(!want_vrr(VrrMode::Off, true));
        assert!(want_vrr(VrrMode::On, false));
        assert!(want_vrr(VrrMode::Fullscreen, true));
        assert!(!want_vrr(VrrMode::Fullscreen, false));
    }

    #[test]
    fn tearing_needs_config_fullscreen_and_the_client_hint() {
        assert!(tearing_allowed(true, true, true));
        assert!(!tearing_allowed(false, true, true));
        assert!(!tearing_allowed(true, false, true));
        assert!(!tearing_allowed(true, true, false));
    }

    #[test]
    fn render_delay_schedules_before_the_next_vblank() {
        let r = Duration::from_micros(16_667);
        assert_eq!(render_at(r, Duration::ZERO), Duration::ZERO);
        assert_eq!(
            render_at(r, Duration::from_millis(4)),
            Duration::from_micros(12_667)
        );
        // A delay longer than the frame means "render now".
        assert_eq!(render_at(r, Duration::from_millis(20)), Duration::ZERO);
    }
}
