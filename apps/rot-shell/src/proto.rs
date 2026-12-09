//! Client side of the compositor's tag and window protocols:
//! ext-workspace-v1 (tags per output) and wlr-foreign-toplevel-management
//! (window titles and the activated state).
//!
//! ROT-GAP(shell-ext-toplevel-list): window titles come from wlr-foreign-
//! toplevel-management only. ext-foreign-toplevel-list-v1 carries no
//! activated state and its handles cannot be matched to wlr handles, so it
//! adds nothing for a focused-title module.

use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
use smithay_client_toolkit::reexports::client::{Connection, QueueHandle, WEnum};
use smithay_client_toolkit::reexports::protocols::ext::workspace::v1::client::{
    ext_workspace_group_handle_v1::{self as group, ExtWorkspaceGroupHandleV1},
    ext_workspace_handle_v1::{self as workspace, ExtWorkspaceHandleV1},
    ext_workspace_manager_v1::{self as manager, ExtWorkspaceManagerV1},
};
use smithay_client_toolkit::reexports::protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as top, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self as top_mgr, ZwlrForeignToplevelManagerV1},
};

use crate::modules::Ws;
use crate::wl::State;

pub struct WsMgrData;
pub struct WsGroupData;
pub struct WsData;
pub struct TopMgrData;
pub struct TopData;

pub struct WsEntry {
    pub handle: ExtWorkspaceHandleV1,
    pub name: String,
    pub coords: Vec<u32>,
    pub state: u32,
}

pub struct Group {
    pub handle: ExtWorkspaceGroupHandleV1,
    pub outputs: Vec<WlOutput>,
    pub members: Vec<ExtWorkspaceHandleV1>,
}

pub struct Top {
    pub handle: ZwlrForeignToplevelHandleV1,
    pub title: String,
    pub activated: bool,
    pub outputs: Vec<WlOutput>,
}

#[derive(Default)]
pub struct Protos {
    pub ws_mgr: Option<ExtWorkspaceManagerV1>,
    pub groups: Vec<Group>,
    pub workspaces: Vec<WsEntry>,
    pub top_mgr: Option<ZwlrForeignToplevelManagerV1>,
    pub tops: Vec<Top>,
    /// Set by `done` events; the loop repaints the bars and clears it.
    pub dirty: bool,
}

const ACTIVE: u32 = 1;
const URGENT: u32 = 2;
const HIDDEN: u32 = 4;

impl Protos {
    /// The workspaces of `output`'s group in tag order, with their handles.
    pub fn output_workspaces(&self, output: &WlOutput) -> (Vec<ExtWorkspaceHandleV1>, Vec<Ws>) {
        let Some(g) = self.groups.iter().find(|g| g.outputs.contains(output)) else {
            return (vec![], vec![]);
        };
        let mut list: Vec<&WsEntry> = g
            .members
            .iter()
            .filter_map(|h| self.workspaces.iter().find(|w| &w.handle == h))
            .collect();
        list.sort_by(|a, b| a.coords.cmp(&b.coords));
        (
            list.iter().map(|w| w.handle.clone()).collect(),
            list.iter()
                .map(|w| Ws {
                    name: w.name.clone(),
                    active: w.state & ACTIVE != 0,
                    urgent: w.state & URGENT != 0,
                    hidden: w.state & HIDDEN != 0,
                })
                .collect(),
        )
    }

    /// Title of the activated window on `output`.
    pub fn focused_title(&self, output: &WlOutput) -> Option<String> {
        self.tops
            .iter()
            .find(|t| t.activated && (t.outputs.is_empty() || t.outputs.contains(output)))
            .map(|t| t.title.clone())
    }

    pub fn activate_workspace(&self, h: &ExtWorkspaceHandleV1) {
        h.activate();
        if let Some(m) = &self.ws_mgr {
            m.commit();
        }
    }
}

// ── ext-workspace-v1 ────────────────────────────────────────────────────

impl Dispatch2<ExtWorkspaceManagerV1, State> for WsMgrData {
    fn event(
        &self,
        st: &mut State,
        _: &ExtWorkspaceManagerV1,
        e: manager::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let p = &mut st.protos;
        match e {
            manager::Event::WorkspaceGroup { workspace_group } => p.groups.push(Group {
                handle: workspace_group,
                outputs: vec![],
                members: vec![],
            }),
            manager::Event::Workspace { workspace } => p.workspaces.push(WsEntry {
                handle: workspace,
                name: String::new(),
                coords: vec![],
                state: 0,
            }),
            manager::Event::Done => p.dirty = true,
            manager::Event::Finished => {
                p.ws_mgr = None;
                p.groups.clear();
                p.workspaces.clear();
                p.dirty = true;
            }
            _ => {}
        }
    }

    smithay_client_toolkit::reexports::client::event_created_child!(State, ExtWorkspaceManagerV1, [
        manager::EVT_WORKSPACE_GROUP_OPCODE => (ExtWorkspaceGroupHandleV1, WsGroupData),
        manager::EVT_WORKSPACE_OPCODE => (ExtWorkspaceHandleV1, WsData),
    ]);
}

impl Dispatch2<ExtWorkspaceGroupHandleV1, State> for WsGroupData {
    fn event(
        &self,
        st: &mut State,
        h: &ExtWorkspaceGroupHandleV1,
        e: group::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let p = &mut st.protos;
        let Some(g) = p.groups.iter_mut().find(|g| &g.handle == h) else {
            return;
        };
        match e {
            group::Event::OutputEnter { output } => g.outputs.push(output),
            group::Event::OutputLeave { output } => g.outputs.retain(|o| o != &output),
            group::Event::WorkspaceEnter { workspace } => g.members.push(workspace),
            group::Event::WorkspaceLeave { workspace } => g.members.retain(|w| w != &workspace),
            group::Event::Removed => {
                p.groups.retain(|g| &g.handle != h);
                h.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch2<ExtWorkspaceHandleV1, State> for WsData {
    fn event(
        &self,
        st: &mut State,
        h: &ExtWorkspaceHandleV1,
        e: workspace::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let p = &mut st.protos;
        let Some(w) = p.workspaces.iter_mut().find(|w| &w.handle == h) else {
            return;
        };
        match e {
            workspace::Event::Name { name } => w.name = name,
            workspace::Event::Coordinates { coordinates } => {
                w.coords = coordinates
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_ne_bytes(*c))
                    .collect();
            }
            workspace::Event::State { state } => {
                w.state = match state {
                    WEnum::Value(v) => v.bits(),
                    WEnum::Unknown(u) => u,
                };
            }
            workspace::Event::Removed => {
                p.workspaces.retain(|w| &w.handle != h);
                for g in &mut p.groups {
                    g.members.retain(|m| m != h);
                }
                h.destroy();
            }
            _ => {}
        }
    }
}

// ── wlr-foreign-toplevel-management ─────────────────────────────────────

impl Dispatch2<ZwlrForeignToplevelManagerV1, State> for TopMgrData {
    fn event(
        &self,
        st: &mut State,
        _: &ZwlrForeignToplevelManagerV1,
        e: top_mgr::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match e {
            top_mgr::Event::Toplevel { toplevel } => st.protos.tops.push(Top {
                handle: toplevel,
                title: String::new(),
                activated: false,
                outputs: vec![],
            }),
            top_mgr::Event::Finished => {
                st.protos.top_mgr = None;
                st.protos.tops.clear();
                st.protos.dirty = true;
            }
            _ => {}
        }
    }

    smithay_client_toolkit::reexports::client::event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        top_mgr::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, TopData),
    ]);
}

impl Dispatch2<ZwlrForeignToplevelHandleV1, State> for TopData {
    fn event(
        &self,
        st: &mut State,
        h: &ZwlrForeignToplevelHandleV1,
        e: top::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let p = &mut st.protos;
        let Some(t) = p.tops.iter_mut().find(|t| &t.handle == h) else {
            return;
        };
        match e {
            top::Event::Title { title } => t.title = title,
            top::Event::OutputEnter { output } => t.outputs.push(output),
            top::Event::OutputLeave { output } => t.outputs.retain(|o| o != &output),
            top::Event::State { state } => {
                t.activated = state
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|c| u32::from_ne_bytes(*c) == top::State::Activated as u32);
            }
            top::Event::Done => p.dirty = true,
            top::Event::Closed => {
                p.tops.retain(|t| &t.handle != h);
                p.dirty = true;
                h.destroy();
            }
            _ => {}
        }
    }
}
