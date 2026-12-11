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

#[derive(Clone, Debug)]
pub struct SurfaceFeedback {
    pub render: DmabufFeedback,
    pub scanout: DmabufFeedback,
}

pub fn want_vrr(mode: VrrMode, fullscreen_shown: bool) -> bool {
    match mode {
        VrrMode::Off => false,
        VrrMode::On => true,
        VrrMode::Fullscreen => fullscreen_shown,
    }
}

pub fn tearing_allowed(allow: bool, fullscreen_shown: bool, hint_async: bool) -> bool {
    allow && fullscreen_shown && hint_async
}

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

    pub fn import_dmabuf(&mut self, dmabuf: &Dmabuf) -> bool {
        match self {
            Backend::Udev(u) => u.import_dmabuf(dmabuf),
            Backend::Winit(w) => w.backend.renderer().import_dmabuf(dmabuf, None).is_ok(),
        }
    }

    pub fn with_renderer<T>(
        &mut self,
        f: impl FnOnce(&mut smithay::backend::renderer::gles::GlesRenderer) -> T,
    ) -> Option<T> {
        match self {
            Backend::Udev(u) => u.with_renderer(f),
            Backend::Winit(w) => Some(f(w.backend.renderer())),
        }
    }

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

pub fn render(rot: &mut Rot, output: &Output) {
    if rot.c.dpms_off {
        return;
    }
    match rot.backend {
        Backend::Udev(_) => udev::render(rot, output),
        Backend::Winit(_) => winit::render(rot, output),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OffHead {
    pub name: String,
    pub description: String,

    pub physical: (i32, i32),
    pub identity: crate::edid::Identity,
    pub modes: Vec<crate::outman::ModeInfo>,
    pub preferred: Option<crate::outman::ModeInfo>,
}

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
    pub fn output_settings(&self, name: &str) -> OutputSettings {
        let mut s = self.configured_settings(name);
        s.enabled &= !self.lid.hides(name);
        s
    }

    pub fn output_key(&self, name: &str) -> String {
        let mut all: Vec<(&str, &str)> = self
            .output_keys
            .iter()
            .map(|(c, k)| (c.as_str(), k.as_str()))
            .collect();
        all.sort_unstable();
        let keys = rot_desktop::outputs::resolve_keys(&all);
        all.iter()
            .zip(keys)
            .find(|((c, _), _)| *c == name)
            .map_or_else(|| name.to_string(), |(_, k)| k)
    }

    fn configured_settings(&self, name: &str) -> OutputSettings {
        let key = self.output_key(name);
        if let Some(s) = self.output_runtime.get(&key) {
            return *s;
        }
        let cfg = self.config.output(&key, name);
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

pub fn apply_output_config(rot: &mut Rot, output: &Output) {
    let s = rot.c.output_settings(&output.name());
    if let Err(e) = apply_output_settings(rot, output, &s) {
        tracing::warn!(output = %output.name(), "{e}");
    }
}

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

pub fn gamma_size(rot: &Rot, output: &Output) -> u32 {
    match rot.backend {
        Backend::Udev(_) => udev::gamma_size(rot, output),
        Backend::Winit(_) => 0,
    }
}

pub fn set_gamma(rot: &mut Rot, output: &Output, ramp: Option<Vec<u16>>) -> Result<(), String> {
    match rot.backend {
        Backend::Udev(_) => udev::set_gamma(rot, output, ramp),
        Backend::Winit(_) => Err("no gamma on the nested backend".into()),
    }
}

pub fn sync_enabled(rot: &mut Rot) {
    if let Backend::Udev(_) = rot.backend {
        udev::sync_enabled(rot);
    }
}

pub fn set_leds(rot: &mut Rot, leds: smithay::input::keyboard::LedState) {
    if let Backend::Udev(u) = &mut rot.backend {
        u.set_leds(leds);
    }
}

pub fn set_power(rot: &mut Rot, on: bool) {
    if let Backend::Udev(_) = rot.backend {
        udev::set_power(rot, on);
    }
}

pub fn apply_pointer_config(rot: &mut Rot) {
    if let Backend::Udev(u) = &mut rot.backend {
        let input = rot.c.config.raw.input.clone();
        u.configure_devices(&input);
    }
}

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

pub fn refresh_interval(output: &Output) -> Duration {
    output
        .current_mode()
        .filter(|m| m.refresh > 0)
        .map(|m| Duration::from_micros(1_000_000_000 / m.refresh as u64))
        .unwrap_or(Duration::from_micros(16_667))
}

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
    pub fn frame_finished(&mut self, output: &Output) {
        self.send_frames(output);
        self.frame_done(output);
    }
}
