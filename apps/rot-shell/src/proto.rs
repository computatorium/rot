//! Client side of the compositor's tag and window protocols:
//! ext-workspace-v1 (tags per output) and wlr-foreign-toplevel-management
//! (window titles and the activated state).
//!
//! These run on rot-ui's own Wayland connection and event loop
//! ([`rot_ui::Wire`]): the `Dispatch2` handlers below update a [`Live`]
//! state shared with the app, which publishes a [`Protos`] snapshot (keyed
//! by output name) to the UI through rot-ui's `Waker` on every `done`.
//!
//! ROT-GAP(shell-ext-toplevel-list): window titles come from wlr-foreign-
//! toplevel-management only. ext-foreign-toplevel-list-v1 carries no
//! activated state and its handles cannot be matched to wlr handles, so it
//! adds nothing for a focused-title module.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rot_ui::{Waker, Wire, WlState};
use sctk::dispatch2::Dispatch2;
use sctk::reexports::client::protocol::wl_output::WlOutput;
use sctk::reexports::client::{Connection, QueueHandle, WEnum};
use sctk::reexports::protocols::ext::workspace::v1::client::{
    ext_workspace_group_handle_v1::{self as group, ExtWorkspaceGroupHandleV1},
    ext_workspace_handle_v1::{self as workspace, ExtWorkspaceHandleV1},
    ext_workspace_manager_v1::{self as manager, ExtWorkspaceManagerV1},
};
use sctk::reexports::protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as top, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self as top_mgr, ZwlrForeignToplevelManagerV1},
};
use smithay_client_toolkit as sctk;

use crate::Msg;
use crate::modules::Ws;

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
pub struct Live {
    pub ws_mgr: Option<ExtWorkspaceManagerV1>,
    pub groups: Vec<Group>,
    pub workspaces: Vec<WsEntry>,
    pub top_mgr: Option<ZwlrForeignToplevelManagerV1>,
    pub tops: Vec<Top>,
    /// The compositor's outputs with their keys, as of the last event.
    pub keys: Vec<(WlOutput, String)>,
    tx: Option<Waker>,
}

const ACTIVE: u32 = 1;
const URGENT: u32 = 2;
const HIDDEN: u32 = 4;

impl Live {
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

    fn snapshot(&self) -> Protos {
        let mut outputs = HashMap::new();
        for (o, key) in &self.keys {
            outputs.insert(
                key.clone(),
                OutputView {
                    tags: self.output_workspaces(o).1,
                    title: self.focused_title(o),
                },
            );
        }
        Protos { outputs }
    }

    /// Send the current picture to the UI.
    fn publish(&self) {
        if let Some(tx) = &self.tx {
            tx.send(Msg::Protos(Box::new(self.snapshot())));
        }
    }
}

/// The protocol state shared between rot-ui's handlers and the app.
pub struct Tracker(RefCell<Live>);

impl Tracker {
    /// Bind the wanted managers on rot-ui's connection; `None` when none is
    /// available (each missing one logs a line and its module hides).
    pub fn bind(
        wire: &mut Wire<'_>,
        waker: Waker,
        want_tags: bool,
        want_title: bool,
    ) -> Option<Rc<Tracker>> {
        let qh = wire.queue();
        let live = Live {
            ws_mgr: want_tags
                .then(|| wire.globals().bind(&qh, 1..=1, WsMgrData).ok())
                .flatten(),
            top_mgr: want_title
                .then(|| wire.globals().bind(&qh, 1..=3, TopMgrData).ok())
                .flatten(),
            tx: Some(waker),
            ..Live::default()
        };
        if want_tags && live.ws_mgr.is_none() {
            eprintln!("rot-shell: tags module hidden: the compositor has no ext-workspace-v1");
        }
        if want_title && live.top_mgr.is_none() {
            eprintln!(
                "rot-shell: title module hidden: the compositor has no wlr-foreign-toplevel-management"
            );
        }
        if live.ws_mgr.is_none() && live.top_mgr.is_none() {
            return None;
        }
        let me = Rc::new(Tracker(RefCell::new(live)));
        wire.set_extra(me.clone());
        Some(me)
    }

    /// The outputs changed (added, renamed, removed): refresh the bars.
    pub fn outputs_changed(&self, keys: Vec<(WlOutput, String)>) {
        let mut l = self.0.borrow_mut();
        l.keys = keys;
        l.publish();
    }

    /// Switch `output` to its `index`th tag.
    pub fn activate(&self, output: &str, index: usize) {
        let l = self.0.borrow();
        let found = l.keys.iter().find(|(_, k)| k == output).map(|(o, _)| o);
        if let Some(o) = found
            && let Some(h) = l.output_workspaces(o).0.get(index)
        {
            l.activate_workspace(h);
        }
    }
}

// ── ext-workspace-v1 ────────────────────────────────────────────────────

impl Dispatch2<ExtWorkspaceManagerV1, WlState> for WsMgrData {
    fn event(
        &self,
        st: &mut WlState,
        _: &ExtWorkspaceManagerV1,
        e: manager::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let keys = st.output_keys();
        let Some(shared) = st.extra::<Tracker>() else {
            return;
        };
        let mut live = shared.0.borrow_mut();
        let p = &mut *live;
        p.keys = keys;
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
            manager::Event::Done => p.publish(),
            manager::Event::Finished => {
                p.ws_mgr = None;
                p.groups.clear();
                p.workspaces.clear();
                p.publish();
            }
            _ => {}
        }
    }

    smithay_client_toolkit::reexports::client::event_created_child!(WlState, ExtWorkspaceManagerV1, [
        manager::EVT_WORKSPACE_GROUP_OPCODE => (ExtWorkspaceGroupHandleV1, WsGroupData),
        manager::EVT_WORKSPACE_OPCODE => (ExtWorkspaceHandleV1, WsData),
    ]);
}

impl Dispatch2<ExtWorkspaceGroupHandleV1, WlState> for WsGroupData {
    fn event(
        &self,
        st: &mut WlState,
        h: &ExtWorkspaceGroupHandleV1,
        e: group::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let keys = st.output_keys();
        let Some(shared) = st.extra::<Tracker>() else {
            return;
        };
        let mut live = shared.0.borrow_mut();
        let p = &mut *live;
        p.keys = keys;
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

impl Dispatch2<ExtWorkspaceHandleV1, WlState> for WsData {
    fn event(
        &self,
        st: &mut WlState,
        h: &ExtWorkspaceHandleV1,
        e: workspace::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let keys = st.output_keys();
        let Some(shared) = st.extra::<Tracker>() else {
            return;
        };
        let mut live = shared.0.borrow_mut();
        let p = &mut *live;
        p.keys = keys;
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

impl Dispatch2<ZwlrForeignToplevelManagerV1, WlState> for TopMgrData {
    fn event(
        &self,
        st: &mut WlState,
        _: &ZwlrForeignToplevelManagerV1,
        e: top_mgr::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let Some(shared) = st.extra::<Tracker>() else {
            return;
        };
        let mut live = shared.0.borrow_mut();
        let p = &mut *live;
        match e {
            top_mgr::Event::Toplevel { toplevel } => p.tops.push(Top {
                handle: toplevel,
                title: String::new(),
                activated: false,
                outputs: vec![],
            }),
            top_mgr::Event::Finished => {
                p.top_mgr = None;
                p.tops.clear();
                p.publish();
            }
            _ => {}
        }
    }

    smithay_client_toolkit::reexports::client::event_created_child!(WlState, ZwlrForeignToplevelManagerV1, [
        top_mgr::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, TopData),
    ]);
}

impl Dispatch2<ZwlrForeignToplevelHandleV1, WlState> for TopData {
    fn event(
        &self,
        st: &mut WlState,
        h: &ZwlrForeignToplevelHandleV1,
        e: top::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let keys = st.output_keys();
        let Some(shared) = st.extra::<Tracker>() else {
            return;
        };
        let mut live = shared.0.borrow_mut();
        let p = &mut *live;
        p.keys = keys;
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
            top::Event::Done => p.publish(),
            top::Event::Closed => {
                p.tops.retain(|t| &t.handle != h);
                p.publish();
                h.destroy();
            }
            _ => {}
        }
    }
}

// ── snapshot for the UI thread ──────────────────────────────────────────

/// What one output's bar shows from these protocols.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputView {
    pub tags: Vec<Ws>,
    pub title: Option<String>,
}

/// The tags and the focused title of every output, by output key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Protos {
    pub outputs: HashMap<String, OutputView>,
}

impl Protos {
    pub fn tags(&self, output: &str) -> &[Ws] {
        self.outputs.get(output).map_or(&[], |o| o.tags.as_slice())
    }

    pub fn title(&self, output: &str) -> Option<String> {
        self.outputs.get(output)?.title.clone()
    }
}
