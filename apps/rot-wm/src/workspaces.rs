//! `ext-workspace-v1`: Rot's tags as workspaces, so standards-based bars
//! (waybar `ext/workspaces`, …) show and switch them.
//!
//! One workspace group per output; one workspace per tag of that output:
//! name = tag name, coordinates = [tag index], id = `<output>:<index>`,
//! state active (visible) / urgent / hidden (empty and not visible).
//! Capabilities: activate (→ view that tag only) and deactivate (→ hide
//! it, only while another tag stays visible). Creating, removing and
//! assigning workspaces are not offered (tags are fixed per session).
//!
//! [`refresh`] runs from `Rot::apply`'s change emission and sends only
//! differences, then one `done` per manager; nothing runs per frame.

use std::collections::HashMap;

use rot_layout::{OutputId, State, Tags};
use smithay::reexports::wayland_protocols::ext::workspace::v1::server::{
    ext_workspace_group_handle_v1::{self, ExtWorkspaceGroupHandleV1},
    ext_workspace_handle_v1::{self, ExtWorkspaceHandleV1},
    ext_workspace_manager_v1::{self, ExtWorkspaceManagerV1},
};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};

use crate::state::Rot;

const VERSION: u32 = 1;

/// One tag as a workspace (pure; see [`tag_workspaces`]).
#[derive(Clone, Debug, PartialEq)]
pub struct WsInfo {
    pub index: u8,
    pub name: String,
    pub active: bool,
    pub urgent: bool,
    pub hidden: bool,
}

impl WsInfo {
    fn state(&self) -> ext_workspace_handle_v1::State {
        let mut s = ext_workspace_handle_v1::State::empty();
        if self.active {
            s |= ext_workspace_handle_v1::State::Active;
        }
        if self.urgent {
            s |= ext_workspace_handle_v1::State::Urgent;
        }
        if self.hidden {
            s |= ext_workspace_handle_v1::State::Hidden;
        }
        s
    }
}

/// The workspaces of one output, in tag order.
pub fn tag_workspaces(st: &State, output: OutputId) -> Vec<WsInfo> {
    let Some(o) = st.output(output) else {
        return Vec::new();
    };
    o.tags()
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let i = i as u8;
            let on = |w: &&rot_layout::Window| w.output == Some(output) && w.tags.contains(i);
            let occupied = st.windows().iter().any(|w| on(&w));
            let visible = o.visible().contains(i);
            WsInfo {
                index: i,
                name: t.name.clone().unwrap_or_else(|| (i + 1).to_string()),
                active: visible,
                urgent: st.windows().iter().filter(on).any(|w| w.urgent),
                hidden: !occupied && !visible,
            }
        })
        .collect()
}

/// What deactivating `tag` does: hide it if another tag stays visible.
pub fn deactivate(visible: Tags, tag: u8) -> Option<Tags> {
    let left = Tags(visible.0 & !Tags::single(tag).0);
    (visible.contains(tag) && !left.is_empty()).then_some(Tags::single(tag))
}

struct Group {
    output: OutputId,
    name: String,
    handle: ExtWorkspaceGroupHandleV1,
    entered: bool,
    workspaces: Vec<(ExtWorkspaceHandleV1, WsInfo)>,
}

struct Manager {
    handle: ExtWorkspaceManagerV1,
    groups: Vec<Group>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Activate(OutputId, u8),
    Deactivate(OutputId, u8),
}

#[derive(Default)]
pub struct Workspaces {
    managers: Vec<Manager>,
    pending: Vec<(ClientId, Op)>,
}

impl Workspaces {
    pub fn new(dh: &DisplayHandle) -> Workspaces {
        dh.create_global::<Rot, ExtWorkspaceManagerV1, ()>(VERSION, ());
        Workspaces::default()
    }
}

/// Bring every bound manager up to date.
pub fn refresh(rot: &mut Rot) {
    if rot.c.workspaces.managers.is_empty() {
        return;
    }
    let outputs: Vec<(OutputId, String, Vec<WsInfo>)> = rot
        .c
        .outputs
        .iter()
        .map(|e| (e.id, e.output.name(), tag_workspaces(&rot.c.wm.state, e.id)))
        .collect();
    let dh = rot.c.dh.clone();
    let wl_outputs: HashMap<OutputId, smithay::output::Output> = rot
        .c
        .outputs
        .iter()
        .map(|e| (e.id, e.output.clone()))
        .collect();
    for m in &mut rot.c.workspaces.managers {
        let Some(client) = m.handle.client() else {
            continue;
        };
        let mut changed = false;
        // Removed outputs.
        m.groups.retain(|g| {
            let keep = outputs.iter().any(|(id, ..)| *id == g.output);
            if !keep {
                for (ws, _) in &g.workspaces {
                    g.handle.workspace_leave(ws);
                    ws.removed();
                }
                g.handle.removed();
                changed = true;
            }
            keep
        });
        for (oid, oname, infos) in &outputs {
            if !m.groups.iter().any(|g| g.output == *oid) {
                let Ok(handle) = client
                    .create_resource::<ExtWorkspaceGroupHandleV1, OutputId, Rot>(
                        &dh,
                        m.handle.version(),
                        *oid,
                    )
                else {
                    continue;
                };
                m.handle.workspace_group(&handle);
                handle.capabilities(ext_workspace_group_handle_v1::GroupCapabilities::empty());
                m.groups.push(Group {
                    output: *oid,
                    name: oname.clone(),
                    handle,
                    entered: false,
                    workspaces: Vec::new(),
                });
                changed = true;
            }
            let Some(g) = m.groups.iter_mut().find(|g| g.output == *oid) else {
                continue;
            };
            if !g.entered
                && let Some(o) = wl_outputs.get(oid)
            {
                for wo in o.client_outputs(&client) {
                    g.handle.output_enter(&wo);
                    g.entered = true;
                    changed = true;
                }
            }
            for info in infos {
                match g.workspaces.iter_mut().find(|(_, i)| i.index == info.index) {
                    None => {
                        let Ok(ws) = client
                            .create_resource::<ExtWorkspaceHandleV1, (OutputId, u8), Rot>(
                                &dh,
                                m.handle.version(),
                                (*oid, info.index),
                            )
                        else {
                            continue;
                        };
                        m.handle.workspace(&ws);
                        ws.id(format!("{}:{}", g.name, info.index + 1));
                        ws.name(info.name.clone());
                        ws.coordinates(u32::from(info.index).to_ne_bytes().to_vec());
                        ws.state(info.state());
                        ws.capabilities(
                            ext_workspace_handle_v1::WorkspaceCapabilities::Activate
                                | ext_workspace_handle_v1::WorkspaceCapabilities::Deactivate,
                        );
                        g.handle.workspace_enter(&ws);
                        g.workspaces.push((ws, info.clone()));
                        changed = true;
                    }
                    Some((ws, old)) if old != info => {
                        if old.name != info.name {
                            ws.name(info.name.clone());
                        }
                        if old.state() != info.state() {
                            ws.state(info.state());
                        }
                        *old = info.clone();
                        changed = true;
                    }
                    Some(_) => {}
                }
            }
        }
        if changed {
            m.handle.done();
        }
    }
}

impl GlobalDispatch<ExtWorkspaceManagerV1, ()> for Rot {
    fn bind(
        rot: &mut Rot,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ExtWorkspaceManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Rot>,
    ) {
        let handle = init.init(resource, ());
        rot.c.workspaces.managers.push(Manager {
            handle,
            groups: Vec::new(),
        });
        refresh(rot);
    }
}

impl Dispatch<ExtWorkspaceManagerV1, ()> for Rot {
    fn request(
        rot: &mut Rot,
        client: &Client,
        manager: &ExtWorkspaceManagerV1,
        request: ext_workspace_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
        match request {
            ext_workspace_manager_v1::Request::Commit => {
                let id = client.id();
                let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut rot.c.workspaces.pending)
                    .into_iter()
                    .partition(|(c, _)| *c == id);
                rot.c.workspaces.pending = rest;
                if rot.c.lock.is_locked() || mine.is_empty() {
                    return;
                }
                for (_, op) in mine {
                    let st = &mut rot.c.wm.state;
                    match op {
                        Op::Activate(o, t) => {
                            st.focus_output(o);
                            st.view(o, Tags::single(t));
                        }
                        Op::Deactivate(o, t) => {
                            let vis = st.output(o).map(|x| x.visible()).unwrap_or_default();
                            if let Some(tags) = deactivate(vis, t) {
                                st.toggle_view(o, tags);
                            }
                        }
                    }
                }
                rot.apply();
            }
            ext_workspace_manager_v1::Request::Stop => {
                rot.c.workspaces.managers.retain(|m| &m.handle != manager);
                manager.finished();
            }
            _ => {}
        }
    }

    fn destroyed(rot: &mut Rot, _client: ClientId, manager: &ExtWorkspaceManagerV1, _data: &()) {
        rot.c.workspaces.managers.retain(|m| &m.handle != manager);
    }
}

impl Dispatch<ExtWorkspaceGroupHandleV1, OutputId> for Rot {
    fn request(
        _rot: &mut Rot,
        _client: &Client,
        _group: &ExtWorkspaceGroupHandleV1,
        _request: ext_workspace_group_handle_v1::Request,
        _data: &OutputId,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
        // create_workspace is not advertised; destroy needs no action.
    }

    fn destroyed(
        rot: &mut Rot,
        _client: ClientId,
        group: &ExtWorkspaceGroupHandleV1,
        _data: &OutputId,
    ) {
        for m in &mut rot.c.workspaces.managers {
            m.groups.retain(|g| &g.handle != group);
        }
    }
}

impl Dispatch<ExtWorkspaceHandleV1, (OutputId, u8)> for Rot {
    fn request(
        rot: &mut Rot,
        client: &Client,
        _ws: &ExtWorkspaceHandleV1,
        request: ext_workspace_handle_v1::Request,
        data: &(OutputId, u8),
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
        let (o, t) = *data;
        let op = match request {
            ext_workspace_handle_v1::Request::Activate => Op::Activate(o, t),
            ext_workspace_handle_v1::Request::Deactivate => Op::Deactivate(o, t),
            // assign/remove are not advertised; destroy needs no action.
            _ => return,
        };
        rot.c.workspaces.pending.push((client.id(), op));
    }

    fn destroyed(
        rot: &mut Rot,
        _client: ClientId,
        ws: &ExtWorkspaceHandleV1,
        _data: &(OutputId, u8),
    ) {
        for m in &mut rot.c.workspaces.managers {
            for g in &mut m.groups {
                g.workspaces.retain(|(w, _)| w != ws);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rot_layout::{Rect, WindowId, WindowProps, default_rules};

    #[test]
    fn tags_map_to_workspace_states() {
        let mut st = State::new(4);
        let o = OutputId(1);
        let r = Rect::new(0.0, 0.0, 800.0, 600.0);
        st.add_output(o, "X-1", r, r, 1.0);
        st.set_tag_name(o, 1, Some("web".into()));
        st.add_window(WindowId(1), WindowProps::default(), &default_rules());
        st.add_window(WindowId(2), WindowProps::default(), &default_rules());
        st.tag_window(WindowId(2), Tags::single(2));
        st.set_urgent(WindowId(2), true);
        let ws = tag_workspaces(&st, o);
        assert_eq!(ws.len(), 4);
        // Tag 1: visible and occupied.
        assert!(ws[0].active && !ws[0].hidden && !ws[0].urgent);
        assert_eq!(ws[0].name, "1");
        // Tag 2: named, empty, not visible → hidden.
        assert_eq!(ws[1].name, "web");
        assert!(!ws[1].active && ws[1].hidden);
        // Tag 3: occupied by an urgent window, not visible.
        assert!(!ws[2].active && !ws[2].hidden && ws[2].urgent);
        assert_eq!(ws[2].state(), ext_workspace_handle_v1::State::Urgent);
        // Tag 4: empty, hidden.
        assert!(ws[3].hidden);
        // Viewing an empty tag makes it active and not hidden.
        st.toggle_view(o, Tags::single(3));
        let ws = tag_workspaces(&st, o);
        assert!(ws[3].active && !ws[3].hidden);
        assert!(ws[0].active);
    }

    #[test]
    fn deactivate_keeps_one_tag_visible() {
        let both = Tags(0b11);
        assert_eq!(deactivate(both, 0), Some(Tags::single(0)));
        assert_eq!(deactivate(Tags::single(0), 0), None);
        assert_eq!(deactivate(Tags::single(0), 1), None);
    }
}
