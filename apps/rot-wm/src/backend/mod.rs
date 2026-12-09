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
use smithay::utils::Transform;

use crate::config::OutputTransform;
use crate::state::{Core, Rot};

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
            Backend::Udev(u) => u
                .renderer()
                .is_some_and(|r| r.import_dmabuf(dmabuf, None).is_ok()),
            Backend::Winit(w) => w.backend.renderer().import_dmabuf(dmabuf, None).is_ok(),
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
    match rot.backend {
        Backend::Udev(_) => udev::render(rot, output),
        Backend::Winit(_) => winit::render(rot, output),
    }
}

/// Apply `[[output]]` scale/transform/position (and mode on DRM) after a
/// reload.
pub fn apply_output_config(rot: &mut Rot, output: &Output) {
    let name = output.name();
    let cfg = rot.c.config.output(&name).cloned();
    let scale = cfg.as_ref().and_then(|(o, _)| o.scale).unwrap_or(1.0);
    let t = cfg
        .as_ref()
        .and_then(|(o, _)| o.transform)
        .map(transform)
        .unwrap_or(Transform::Normal);
    let pos = cfg.as_ref().and_then(|(o, _)| o.position);
    if let Backend::Udev(_) = rot.backend {
        udev::apply_mode(rot, output, cfg.as_ref().and_then(|(_, m)| *m));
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
                surface_presentation_feedback_flags_from_states(s, states)
            });
        }
    }
    for l in layer_map_for_output(output).layers() {
        l.take_presentation_feedback(&mut fb, surface_primary_scanout_output, |s, _| {
            surface_presentation_feedback_flags_from_states(s, states)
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
