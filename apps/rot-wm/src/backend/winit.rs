//! Nested backend (`--nested`): one output in a window on the host
//! session, for development. Damage-tracked with `OutputDamageTracker`;
//! vblank is estimated from the 60 Hz nominal refresh.

use anyhow::{Context, Result, anyhow};
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::{ImportDma, ImportMemWl};
use smithay::backend::winit::{self, WinitEvent, WinitGraphicsBackend};
use smithay::output::{Mode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
use smithay::utils::Transform;
use smithay::wayland::dmabuf::{DmabufFeedbackBuilder, DmabufState};
use smithay::wayland::presentation::Refresh;
use tracing::{info, warn};

use super::{Backend, finish_after, refresh_interval, take_feedback};
use crate::state::Rot;

pub struct WinitData {
    pub backend: WinitGraphicsBackend<GlesRenderer>,
    damage: Option<OutputDamageTracker>,
    output: Option<Output>,
}

pub fn create() -> Result<(Backend, winit::WinitEventLoop)> {
    let (backend, events) = winit::init::<GlesRenderer>().map_err(|e| anyhow!("{e}"))?;
    Ok((
        Backend::Winit(Box::new(WinitData {
            backend,
            damage: None,
            output: None,
        })),
        events,
    ))
}

/// Create the output and globals that need the renderer; route window
/// events.
pub fn init(
    rot: &mut Rot,
    event_loop: &EventLoop<'static, Rot>,
    events: winit::WinitEventLoop,
) -> Result<()> {
    let Backend::Winit(w) = &mut rot.backend else {
        return Ok(());
    };
    let size = w.backend.window_size();
    let mode = Mode {
        size,
        refresh: 60_000,
    };
    let output = Output::new(
        "nested-1".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Rot".into(),
            model: "Nested".into(),
            serial_number: String::new(),
        },
    );
    output.create_global::<Rot>(&rot.c.dh);
    // winit's GL surface is y-flipped.
    output.change_current_state(Some(mode), Some(Transform::Flipped180), None, None);
    output.set_preferred(mode);
    w.damage = Some(OutputDamageTracker::from_output(&output));
    w.output = Some(output.clone());

    let renderer = w.backend.renderer();
    let shm = renderer.shm_formats();
    let formats = renderer.dmabuf_formats();
    let node =
        smithay::backend::egl::EGLDevice::device_for_display(renderer.egl_context().display())
            .ok()
            .and_then(|d| d.try_get_render_node().ok().flatten());
    rot.c.shm_state.update_formats(shm);
    rot.c.capture.dma = node.map(|n| {
        crate::capture::dma_constraints(n, renderer.egl_context().dmabuf_render_formats())
    });
    let mut dmabuf_state = DmabufState::new();
    let global = match node.and_then(|n| {
        DmabufFeedbackBuilder::new(n.dev_id(), formats.clone())
            .build()
            .ok()
    }) {
        Some(fb) => dmabuf_state.create_global_with_default_feedback::<Rot>(&rot.c.dh, &fb),
        None => {
            warn!("no render node; dmabuf v3 without feedback");
            dmabuf_state.create_global::<Rot>(&rot.c.dh, formats)
        }
    };
    rot.c.dmabuf = Some((dmabuf_state, global));

    rot.add_output(output.clone());

    event_loop
        .handle()
        .insert_source(events, move |event, _, rot| match event {
            WinitEvent::Resized { size, .. } => {
                let mode = Mode {
                    size,
                    refresh: 60_000,
                };
                output.change_current_state(Some(mode), None, None, None);
                output.set_preferred(mode);
                rot.output_changed(&output);
            }
            WinitEvent::Input(event) => rot.process_input_event(event),
            WinitEvent::Redraw => rot.queue_redraw(&output),
            WinitEvent::CloseRequested => rot.c.signal.stop(),
            WinitEvent::Focus(_) => {}
        })
        .map_err(|e| anyhow!("{e}"))
        .context("winit event source")?;
    info!("nested backend ready");
    Ok(())
}

pub fn render(rot: &mut Rot, output: &Output) {
    let Rot { backend, c } = rot;
    let Backend::Winit(w) = backend else { return };
    let Some(damage) = w.damage.as_mut() else {
        return;
    };
    let mut elements = std::mem::take(&mut c.elements);
    let clear =
        crate::render::output_elements(c, w.backend.renderer(), output, true, &mut elements);
    let age = w.backend.buffer_age().unwrap_or(0);
    let result = w
        .backend
        .bind()
        .map_err(|e| e.to_string())
        .and_then(|(r, mut fb)| {
            damage
                .render_output(r, &mut fb, age, &elements, clear)
                .map(|res| (res.damage.cloned(), res.states))
                .map_err(|e| format!("{e:?}"))
        });
    elements.clear();
    c.elements = elements;
    match result {
        Ok((dmg, states)) => {
            c.after_render(output, &states, None);
            crate::capture::serve(c, w.backend.renderer(), output, dmg.is_some());

            if let Some(dmg) = dmg {
                if let Err(e) = w.backend.submit(Some(&dmg)) {
                    warn!(error = %e, "submit");
                }
                let mut fb = take_feedback(c, output, &states);
                fb.presented(
                    c.clock.now(),
                    Refresh::fixed(refresh_interval(output)),
                    0,
                    wp_presentation_feedback::Kind::Vsync,
                );
            }
            if c.lock.is_locked() {
                c.lock.rendered(output);
            }
        }
        Err(e) => warn!(error = %e, "nested render failed"),
    }
    finish_after(rot, output, refresh_interval(output));
}
