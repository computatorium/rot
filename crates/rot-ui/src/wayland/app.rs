//! The application side: [`MultiApp`], the single-window [`App`] and its
//! adapter, the [`Host`] apps act through and the [`Wire`] for extra
//! protocols.

use std::rc::Rc;

use anyhow::Result;
use sctk::reexports::client::QueueHandle;
use sctk::reexports::client::globals::GlobalList;
use sctk::reexports::client::protocol::wl_output;
use smithay_client_toolkit as sctk;

use crate::dialog::DialogId;
use crate::surfaces::{OutputEvent, OutputId, OutputInfo, SurfaceId};
use crate::ui::Ui;
use crate::waker::{Message, Waker};
use crate::widget::{Event, KeyPress};

use super::State;
use super::spec::{LayerSpec, WindowSpec};

/// The application side of the loop for any number of surfaces (see
/// [`run_multi`]). Every callback gets the [`Host`], through which the app
/// opens and closes surfaces and reaches each surface's [`Ui`].
pub trait MultiApp {
    /// Called once when the loop starts, after the compositor's outputs are
    /// known (they are announced right after, as [`OutputEvent::Added`]).
    /// Keep the [`Waker`] to deliver results from worker threads.
    fn start(&mut self, _host: &mut Host<'_>, _waker: Waker) {}
    /// An output appeared, changed or went away.
    fn output(&mut self, _host: &mut Host<'_>, _ev: OutputEvent) {}
    /// Every key press on `surface` first comes here. Return true to
    /// consume it.
    fn key(&mut self, _host: &mut Host<'_>, _surface: SurfaceId, _k: &KeyPress) -> bool {
        false
    }
    /// Widget and window events of `surface` (a dialog's events arrive at
    /// the surface that opened it).
    fn event(&mut self, host: &mut Host<'_>, surface: SurfaceId, e: Event);
    /// A message sent through a [`Waker`], on the UI thread.
    fn message(&mut self, _host: &mut Host<'_>, _msg: Message) {}
    /// The compositor closed a surface (a layer surface whose output went
    /// away); it is already gone from the host.
    fn surface_closed(&mut self, _host: &mut Host<'_>, _surface: SurfaceId) {}
    /// `rot.toml [appearance]` changed; every surface already has the new
    /// theme.
    fn theme_changed(&mut self, _host: &mut Host<'_>, _tokens: &crate::Tokens) {}
    /// A file in the configuration directories changed (`name` such as
    /// `"shell.toml"`): reload yours if it is (keep the last good value
    /// and report `file: key: message` if the new one is invalid).
    fn config_changed(&mut self, _host: &mut Host<'_>, _name: &str) {}
    /// The compositor announced a new scale for `surface` (its text
    /// metrics, and so a content-sized layer surface, may change).
    fn scale_changed(&mut self, _host: &mut Host<'_>, _surface: SurfaceId, _scale: f32) {}
}

/// The loop as the app sees it during a callback.
pub struct Host<'a> {
    pub(super) st: &'a mut State,
}

impl Host<'_> {
    /// Open a top-level surface with its own `Ui`. A layer surface goes to
    /// `output` (`None`: the compositor's choice, normally the focused
    /// output).
    pub fn open(
        &mut self,
        spec: WindowSpec,
        output: Option<OutputId>,
        ui: Ui,
    ) -> Result<SurfaceId> {
        self.st.open_surface(spec, output, ui)
    }

    /// Close a surface with its popups and dialogs. Unknown ids are
    /// ignored.
    pub fn close(&mut self, id: SurfaceId) {
        self.st.close_surface(id);
    }

    /// The widget tree of a surface.
    pub fn ui(&mut self, id: SurfaceId) -> Option<&mut Ui> {
        let i = self.st.idx(id.raw())?;
        self.st.win_mut(i).map(|w| &mut w.ui)
    }

    /// The open top-level surfaces, oldest first.
    pub fn surfaces(&self) -> Vec<SurfaceId> {
        self.st.reg.surfaces()
    }

    /// The output a surface was opened on.
    pub fn output_of(&self, id: SurfaceId) -> Option<OutputId> {
        self.st.reg.output_of(id)
    }

    /// The surfaces opened on `output`.
    pub fn surfaces_on(&self, output: OutputId) -> Vec<SurfaceId> {
        self.st.reg.on_output(output)
    }

    /// One output by id.
    pub fn output(&self, id: OutputId) -> Option<&OutputInfo> {
        self.st.reg.output(id)
    }

    /// The compositor's outputs.
    pub fn outputs(&self) -> &[OutputInfo] {
        self.st.reg.outputs()
    }

    /// Change a layer surface's placement (size, margins, anchor, layer,
    /// keyboard, exclusive zone). Extents are resolved again, so call it
    /// after the content of an [`Extent::Content`] surface changed size.
    pub fn set_layer(&mut self, id: SurfaceId, spec: LayerSpec) {
        self.st.set_layer(id, spec);
    }

    /// End the loop.
    pub fn quit(&mut self) {
        self.st.exit = true;
    }

    /// Close a dialog that `surface` opened; no result reaches the app
    /// (see [`crate::Ui::close_dialog`]). Unknown ids are ignored.
    pub fn close_dialog(&mut self, surface: SurfaceId, id: DialogId) {
        self.st.close_dialog_of(surface.raw(), id);
    }

    /// Bind protocols rot-ui does not know on its own connection.
    pub fn wire(&mut self) -> Wire<'_> {
        Wire { st: self.st }
    }
}

/// Access to rot-ui's own Wayland connection for protocols it does not
/// know (ext-workspace, wlr-output-management, ...). Bind the objects with
/// `wire.globals().bind(&wire.queue(), versions, user_data)` where the user
/// data implements `sctk::dispatch2::Dispatch2<Proxy, WlState>`; their events
/// arrive on rot-ui's loop with no extra thread. Keep the app's state for
/// the handlers in an `Rc` shared with the app ([`Wire::set_extra`]) and send
/// results to the app as [`Message`]s through a [`Waker`]. Requests on the
/// objects are flushed after the callback that made them.
pub struct Wire<'a> {
    pub(super) st: &'a mut State,
}

impl Wire<'_> {
    pub fn globals(&self) -> &GlobalList {
        &self.st.globals
    }

    pub fn queue(&self) -> QueueHandle<State> {
        self.st.qh.clone()
    }

    /// The compositor's outputs with a key (name, else description).
    pub fn output_keys(&self) -> Vec<(wl_output::WlOutput, String)> {
        self.st.output_keys()
    }

    /// Store the state the protocol handlers reach with [`State::extra`].
    pub fn set_extra<T: 'static>(&mut self, extra: Rc<T>) {
        self.st.extra = Some(extra);
    }
}

impl State {
    /// The app's state stored by [`Wire::set_extra`], if it is a `T`.
    pub fn extra<T: 'static>(&self) -> Option<Rc<T>> {
        self.extra.clone()?.downcast::<T>().ok()
    }

    /// The compositor's outputs with a key (name, else description).
    pub fn output_keys(&self) -> Vec<(wl_output::WlOutput, String)> {
        self.output_state
            .outputs()
            .filter_map(|o| {
                let i = self.output_state.info(&o)?;
                Some((o, i.name.or(i.description)?))
            })
            .collect()
    }
}

/// Adapter: an [`App`] with one surface is a [`MultiApp`].
pub(super) struct Single<A: App> {
    pub(super) app: A,
    pub(super) open: Option<(WindowSpec, Ui)>,
    pub(super) surface: Option<SurfaceId>,
}

impl<A: App> MultiApp for Single<A> {
    fn start(&mut self, host: &mut Host<'_>, waker: Waker) {
        self.app.wire(&mut host.wire(), &waker);
        let Some((spec, ui)) = self.open.take() else {
            return;
        };
        match host.open(spec, None, ui) {
            Ok(id) => {
                self.surface = Some(id);
                if let Some(ui) = host.ui(id) {
                    self.app.start(ui, waker);
                }
            }
            Err(e) => {
                eprintln!("rot-ui: {e:#}");
                host.quit();
            }
        }
    }

    fn key(&mut self, host: &mut Host<'_>, s: SurfaceId, k: &KeyPress) -> bool {
        host.ui(s).is_some_and(|ui| self.app.key(ui, k))
    }

    fn event(&mut self, host: &mut Host<'_>, s: SurfaceId, e: Event) {
        if let Some(ui) = host.ui(s) {
            self.app.event(ui, e);
        }
    }

    fn message(&mut self, host: &mut Host<'_>, m: Message) {
        if let Some(id) = self.surface
            && let Some(ui) = host.ui(id)
        {
            self.app.message(ui, m);
        }
    }

    fn surface_closed(&mut self, host: &mut Host<'_>, _: SurfaceId) {
        // The only surface is gone; nothing more can be shown.
        host.quit();
    }

    fn theme_changed(&mut self, host: &mut Host<'_>, tokens: &crate::Tokens) {
        if let Some(id) = self.surface
            && let Some(ui) = host.ui(id)
        {
            self.app.theme_changed(ui, tokens);
        }
    }

    fn config_changed(&mut self, host: &mut Host<'_>, name: &str) {
        if let Some(id) = self.surface
            && let Some(ui) = host.ui(id)
        {
            self.app.config_changed(ui, name);
        }
    }
}

/// The application side of the loop for a single window (see [`run`]).
pub trait App {
    /// Called once before `start`: bind extra protocols on rot-ui's
    /// connection (see [`Wire`]).
    fn wire(&mut self, _wire: &mut Wire<'_>, _waker: &Waker) {}
    /// Every key press first comes here (bindings, list navigation from a
    /// search field…). Return true to consume it.
    fn key(&mut self, _ui: &mut Ui, _k: &KeyPress) -> bool {
        false
    }
    /// Widget and window events.
    fn event(&mut self, ui: &mut Ui, e: Event);
    /// Called once when the loop starts. Keep the [`Waker`] (or clones of
    /// it) to deliver results from worker threads.
    fn start(&mut self, _ui: &mut Ui, _waker: Waker) {}
    /// A message sent through a [`Waker`], on the UI thread.
    fn message(&mut self, _ui: &mut Ui, _msg: Message) {}
    /// `rot.toml [appearance]` changed; the Ui already repaints with the
    /// new theme (semantic tones need nothing here).
    fn theme_changed(&mut self, _ui: &mut Ui, _tokens: &crate::Tokens) {}
    /// A configuration file changed (`name` such as `"monitor.toml"`):
    /// reload yours if it is; on an invalid file keep the last good value
    /// and show `file: key: message` in the status bar.
    fn config_changed(&mut self, _ui: &mut Ui, _name: &str) {}
}
