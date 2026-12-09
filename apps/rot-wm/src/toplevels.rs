use std::collections::HashMap;

use rot_layout::{Tags, WindowId};
use smithay::output::Output;
use smithay::reexports::wayland_protocols_wlr::foreign_toplevel::v1::server::{
    zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::wayland::foreign_toplevel_list::{
    ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState,
};

use crate::state::Rot;

const WLR_VERSION: u32 = 3;

#[derive(Clone, Debug, Default, PartialEq)]
struct Sent {
    title: String,
    app_id: String,
    output: Option<Output>,
    activated: bool,
    fullscreen: bool,
    maximized: bool,
    minimized: bool,
}

#[derive(Default)]
struct Entry {
    ext: Option<ForeignToplevelHandle>,
    wlr: Vec<ZwlrForeignToplevelHandleV1>,
    sent: Option<Sent>,
}

pub struct Toplevels {
    ext: ForeignToplevelListState,
    managers: Vec<ZwlrForeignToplevelManagerV1>,
    entries: HashMap<WindowId, Entry>,
}

impl Toplevels {
    pub fn new(dh: &DisplayHandle) -> Toplevels {
        dh.create_global::<Rot, ZwlrForeignToplevelManagerV1, ()>(WLR_VERSION, ());
        Toplevels {
            ext: ForeignToplevelListState::new_with_filter::<Rot>(
                dh,
                crate::protocols::unrestricted,
            ),
            managers: Vec::new(),
            entries: HashMap::new(),
        }
    }

    pub fn window_added(&mut self, id: WindowId) {
        self.entries.entry(id).or_default();
    }

    pub fn window_of(&self, h: &ForeignToplevelHandle) -> Option<WindowId> {
        h.user_data().get::<WindowId>().copied()
    }

    pub fn identifier(&self, id: WindowId) -> Option<String> {
        self.entries
            .get(&id)?
            .ext
            .as_ref()
            .map(ForeignToplevelHandle::identifier)
    }

    pub fn window_removed(&mut self, id: WindowId) {
        if let Some(e) = self.entries.remove(&id) {
            if let Some(h) = e.ext {
                self.ext.remove_toplevel(&h);
            }
            for h in e.wlr {
                h.closed();
            }
        }
    }
}

fn states(s: &Sent) -> Vec<u8> {
    let mut v = Vec::new();
    if s.activated {
        v.extend_from_slice(
            &(zwlr_foreign_toplevel_handle_v1::State::Activated as u32).to_ne_bytes(),
        );
    }
    if s.fullscreen {
        v.extend_from_slice(
            &(zwlr_foreign_toplevel_handle_v1::State::Fullscreen as u32).to_ne_bytes(),
        );
    }
    if s.maximized {
        v.extend_from_slice(
            &(zwlr_foreign_toplevel_handle_v1::State::Maximized as u32).to_ne_bytes(),
        );
    }
    if s.minimized {
        v.extend_from_slice(
            &(zwlr_foreign_toplevel_handle_v1::State::Minimized as u32).to_ne_bytes(),
        );
    }
    v
}

fn send_output(h: &ZwlrForeignToplevelHandleV1, o: &Output, enter: bool) {
    let Some(client) = h.client() else { return };
    for wo in o.client_outputs(&client) {
        if enter {
            h.output_enter(&wo);
        } else {
            h.output_leave(&wo);
        }
    }
}

fn send_wlr(h: &ZwlrForeignToplevelHandleV1, old: Option<&Sent>, now: &Sent) {
    if old.is_none_or(|o| o.title != now.title) {
        h.title(now.title.clone());
    }
    if old.is_none_or(|o| o.app_id != now.app_id) {
        h.app_id(now.app_id.clone());
    }
    let old_out = old.and_then(|o| o.output.as_ref());
    if old_out != now.output.as_ref() {
        if let Some(o) = old_out {
            send_output(h, o, false);
        }
        if let Some(o) = &now.output {
            send_output(h, o, true);
        }
    }
    if old.is_none_or(|o| {
        (o.activated, o.fullscreen, o.maximized, o.minimized)
            != (now.activated, now.fullscreen, now.maximized, now.minimized)
    }) {
        h.state(states(now));
    }
    h.done();
}

fn new_wlr_handle(
    rot: &Rot,
    manager: &ZwlrForeignToplevelManagerV1,
    id: WindowId,
) -> Option<ZwlrForeignToplevelHandleV1> {
    let client = manager.client()?;
    let h = client
        .create_resource::<ZwlrForeignToplevelHandleV1, WindowId, Rot>(
            &rot.c.dh,
            manager.version(),
            id,
        )
        .ok()?;
    manager.toplevel(&h);
    Some(h)
}

pub fn refresh(rot: &mut Rot) {
    rot.toplevel_handles_for_new();
    let st = &rot.c.wm.state;
    let focused = st.focused();
    let ids: Vec<WindowId> = rot.c.toplevels.entries.keys().copied().collect();
    for id in ids {
        let Some(w) = st.window(id) else { continue };
        let output = w.output.and_then(|o| rot.c.output_by_id(o)).cloned();
        let now = Sent {
            title: String::new(),
            app_id: String::new(),
            output,
            activated: focused == Some(id),
            fullscreen: w.fullscreen,
            maximized: w.maximized,
            minimized: w.minimized.is_some(),
        };
        let entry = rot.c.toplevels.entries.get(&id);
        let old = entry.and_then(|e| e.sent.as_ref());
        let same = old.is_some_and(|o| {
            o.title == w.title
                && o.app_id == w.app_id
                && o.output == now.output
                && o.activated == now.activated
                && o.fullscreen == now.fullscreen
                && o.maximized == now.maximized
                && o.minimized == now.minimized
        });
        if same {
            continue;
        }
        let now = Sent {
            title: w.title.clone(),
            app_id: w.app_id.clone(),
            ..now
        };
        let tl = &mut rot.c.toplevels;
        let e = tl.entries.entry(id).or_default();
        match &e.ext {
            None => {
                let h = tl.ext.new_toplevel::<Rot>(&now.title, &now.app_id);
                h.user_data().insert_if_missing(|| id);
                e.ext = Some(h);
            }
            Some(h) => {
                let old = e.sent.as_ref();
                let mut changed = false;
                if old.is_none_or(|o| o.title != now.title) {
                    h.send_title(&now.title);
                    changed = true;
                }
                if old.is_none_or(|o| o.app_id != now.app_id) {
                    h.send_app_id(&now.app_id);
                    changed = true;
                }
                if changed {
                    h.send_done();
                }
            }
        }
        for h in &e.wlr {
            send_wlr(h, e.sent.as_ref(), &now);
        }
        e.sent = Some(now);
    }
}

impl ForeignToplevelListHandler for Rot {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.c.toplevels.ext
    }
}

impl GlobalDispatch<ZwlrForeignToplevelManagerV1, ()> for Rot {
    fn bind(
        rot: &mut Rot,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Rot>,
    ) {
        let manager = init.init(resource, ());
        let ids: Vec<WindowId> = rot.c.toplevels.entries.keys().copied().collect();
        for id in ids {
            let Some(h) = new_wlr_handle(rot, &manager, id) else {
                continue;
            };
            if let Some(sent) = rot
                .c
                .toplevels
                .entries
                .get(&id)
                .and_then(|e| e.sent.clone())
            {
                send_wlr(&h, None, &sent);
            }
            if let Some(e) = rot.c.toplevels.entries.get_mut(&id) {
                e.wlr.push(h);
            }
        }
        rot.c.toplevels.managers.push(manager);
    }

    fn can_view(client: Client, _data: &()) -> bool {
        crate::protocols::unrestricted(&client)
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for Rot {
    fn request(
        rot: &mut Rot,
        _client: &Client,
        manager: &ZwlrForeignToplevelManagerV1,
        request: zwlr_foreign_toplevel_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Request::Stop = request {
            rot.c.toplevels.managers.retain(|m| m != manager);
            manager.finished();
        }
    }

    fn destroyed(
        rot: &mut Rot,
        _client: ClientId,
        manager: &ZwlrForeignToplevelManagerV1,
        _data: &(),
    ) {
        rot.c.toplevels.managers.retain(|m| m != manager);
    }
}

impl Dispatch<ZwlrForeignToplevelHandleV1, WindowId> for Rot {
    fn request(
        rot: &mut Rot,
        _client: &Client,
        _handle: &ZwlrForeignToplevelHandleV1,
        request: zwlr_foreign_toplevel_handle_v1::Request,
        id: &WindowId,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Request as R;
        let id = *id;
        if rot.c.lock.is_locked() || rot.c.wm.state.window(id).is_none() {
            return;
        }
        match request {
            R::Activate { .. } => {
                activate(rot, id);
            }
            R::Close => rot.close_window(id),
            R::SetFullscreen { output } => {
                if let Some(o) = output.as_ref().and_then(Output::from_resource)
                    && let Some(oid) = rot.c.output_id(&o)
                {
                    rot.c.wm.state.move_to_output(id, oid);
                }
                rot.c.wm.state.set_fullscreen(id, true);
                rot.apply();
            }
            R::UnsetFullscreen => {
                rot.c.wm.state.set_fullscreen(id, false);
                rot.apply();
            }
            R::SetMaximized => {
                rot.c.wm.state.set_maximized(id, true);
                rot.apply();
            }
            R::UnsetMaximized => {
                rot.c.wm.state.set_maximized(id, false);
                rot.apply();
            }
            R::SetMinimized => {
                rot.c.wm.state.set_minimized(id, true);
                rot.apply();
            }
            R::UnsetMinimized => {
                activate(rot, id);
            }

            _ => {}
        }
    }

    fn destroyed(
        rot: &mut Rot,
        _client: ClientId,
        handle: &ZwlrForeignToplevelHandleV1,
        id: &WindowId,
    ) {
        if let Some(e) = rot.c.toplevels.entries.get_mut(id) {
            e.wlr.retain(|h| h != handle);
        }
    }
}

pub fn activate(rot: &mut Rot, id: WindowId) {
    let st = &mut rot.c.wm.state;
    if !st.is_visible(id)
        && let Some(w) = st.window(id)
        && let (Some(o), Some(t)) = (w.output, w.tags.first())
    {
        st.view(o, Tags::single(t));
    }
    rot.c.wm.state.focus(id);
    rot.c.layer_focus = None;
    rot.apply();
}

impl Rot {
    fn toplevel_handles_for_new(&mut self) {
        let managers = self.c.toplevels.managers.clone();
        let ids: Vec<WindowId> = self
            .c
            .toplevels
            .entries
            .iter()
            .filter(|(_, e)| e.sent.is_none() && e.wlr.is_empty())
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            for m in &managers {
                if let Some(h) = new_wlr_handle(self, m, id)
                    && let Some(e) = self.c.toplevels.entries.get_mut(&id)
                {
                    e.wlr.push(h);
                }
            }
        }
    }
}
