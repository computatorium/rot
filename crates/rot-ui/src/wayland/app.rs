use std::rc::Rc;

use anyhow::Result;
use sctk::reexports::client::QueueHandle;
use sctk::reexports::client::globals::GlobalList;
use sctk::reexports::client::protocol::{wl_output, wl_seat};
use smithay_client_toolkit as sctk;

use rot_core::config::LayerTexts;

use crate::dialog::DialogId;
use crate::surfaces::{OutputEvent, OutputId, OutputInfo, SurfaceId};
use crate::ui::Ui;
use crate::waker::{Message, Waker};
use crate::widget::{Event, KeyPress};

use super::State;
use super::lock::{KeyboardState, LockEvent};
use super::spec::{LayerSpec, WindowSpec};

pub trait MultiApp {
    fn start(&mut self, _host: &mut Host<'_>, _waker: Waker) {}

    fn output(&mut self, _host: &mut Host<'_>, _ev: OutputEvent) {}

    fn key(&mut self, _host: &mut Host<'_>, _surface: SurfaceId, _k: &KeyPress) -> bool {
        false
    }

    fn event(&mut self, host: &mut Host<'_>, surface: SurfaceId, e: Event);

    fn message(&mut self, _host: &mut Host<'_>, _msg: Message) {}

    fn surface_closed(&mut self, _host: &mut Host<'_>, _surface: SurfaceId) {}

    fn theme_changed(&mut self, _host: &mut Host<'_>, _tokens: &crate::Tokens) {}

    fn config_changed(&mut self, _host: &mut Host<'_>, _text: LayerTexts) {}

    fn scale_changed(&mut self, _host: &mut Host<'_>, _surface: SurfaceId, _scale: f32) {}

    fn session_lock(&mut self, _host: &mut Host<'_>, _ev: LockEvent) {}

    fn keyboard(&mut self, _host: &mut Host<'_>, _state: &KeyboardState) {}
}

pub struct Host<'a> {
    pub(super) st: &'a mut State,
}

impl Host<'_> {
    pub fn open(
        &mut self,
        spec: WindowSpec,
        output: Option<OutputId>,
        ui: Ui,
    ) -> Result<SurfaceId> {
        self.st.open_surface(spec, output, ui)
    }

    pub fn open_dialog(
        &mut self,
        spec: crate::dialog::DialogSpec,
        ui: Ui,
        parent: Option<String>,
    ) -> Result<SurfaceId> {
        self.st
            .open_free_dialog(spec, ui, parent)
            .map(SurfaceId::new)
    }

    pub fn close(&mut self, id: SurfaceId) {
        self.st.close_surface(id);
    }

    pub fn ui(&mut self, id: SurfaceId) -> Option<&mut Ui> {
        let i = self.st.idx(id.raw())?;
        self.st.win_mut(i).map(|w| &mut w.ui)
    }

    pub fn surfaces(&self) -> Vec<SurfaceId> {
        self.st.reg.surfaces()
    }

    pub fn output_of(&self, id: SurfaceId) -> Option<OutputId> {
        self.st.reg.output_of(id)
    }

    pub fn surfaces_on(&self, output: OutputId) -> Vec<SurfaceId> {
        self.st.reg.on_output(output)
    }

    pub fn output(&self, id: OutputId) -> Option<&OutputInfo> {
        self.st.reg.output(id)
    }

    pub fn outputs(&self) -> &[OutputInfo] {
        self.st.reg.outputs()
    }

    pub fn begin_move(&mut self, id: SurfaceId) {
        self.st.begin_move(id, false);
    }

    pub fn begin_resize(&mut self, id: SurfaceId) {
        self.st.begin_move(id, true);
    }

    pub fn set_layer(&mut self, id: SurfaceId, spec: LayerSpec) {
        self.st.set_layer(id, spec);
    }

    pub fn quit(&mut self) {
        self.st.exit = true;
    }

    pub fn lock_session(&mut self) -> Result<()> {
        self.st.lock_session()
    }

    pub fn unlock_session(&mut self) {
        self.st.unlock_session();
    }

    pub fn close_dialog(&mut self, surface: SurfaceId, id: DialogId) {
        self.st.close_dialog_of(surface.raw(), id);
    }

    pub fn wire(&mut self) -> Wire<'_> {
        Wire { st: self.st }
    }
}

pub struct Wire<'a> {
    pub(super) st: &'a mut State,
}

impl Wire<'_> {
    pub fn globals(&self) -> &GlobalList {
        &self.st.globals
    }

    pub fn shm(&self) -> sctk::shm::Shm {
        sctk::shm::Shm::from(self.st.shm.wl_shm().clone())
    }

    pub fn queue(&self) -> QueueHandle<State> {
        self.st.qh.clone()
    }

    pub fn output_keys(&self) -> Vec<(wl_output::WlOutput, String)> {
        self.st.output_keys()
    }

    pub fn seat(&self) -> Option<wl_seat::WlSeat> {
        self.st.seat.clone()
    }

    pub fn set_extra<T: 'static>(&mut self, extra: Rc<T>) {
        self.st.extra = Some(extra);
    }
}

impl State {
    pub fn extra<T: 'static>(&self) -> Option<Rc<T>> {
        self.extra.clone()?.downcast::<T>().ok()
    }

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
        host.quit();
    }

    fn theme_changed(&mut self, host: &mut Host<'_>, tokens: &crate::Tokens) {
        if let Some(id) = self.surface
            && let Some(ui) = host.ui(id)
        {
            self.app.theme_changed(ui, tokens);
        }
    }

    fn config_changed(&mut self, host: &mut Host<'_>, text: LayerTexts) {
        if let Some(id) = self.surface
            && let Some(ui) = host.ui(id)
        {
            self.app.config_changed(ui, text);
        }
    }
}

pub trait App {
    fn wire(&mut self, _wire: &mut Wire<'_>, _waker: &Waker) {}

    fn key(&mut self, _ui: &mut Ui, _k: &KeyPress) -> bool {
        false
    }

    fn event(&mut self, ui: &mut Ui, e: Event);

    fn start(&mut self, _ui: &mut Ui, _waker: Waker) {}

    fn message(&mut self, _ui: &mut Ui, _msg: Message) {}

    fn theme_changed(&mut self, _ui: &mut Ui, _tokens: &crate::Tokens) {}

    fn config_changed(&mut self, _ui: &mut Ui, _text: LayerTexts) {}
}
