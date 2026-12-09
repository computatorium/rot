//! Client side of the compositor's tag and window protocols:
//! ext-workspace-v1 (tags per output) and wlr-foreign-toplevel-management
//! (window titles and the activated state).
//!
//! rot-ui owns the shell's Wayland connection and its surfaces and has no
//! place for protocols it does not know. These two run on a second
//! connection in their own thread, which publishes a [`Protos`] snapshot
//! (keyed by output name) to the UI thread through rot-ui's `Waker` and
//! takes [`Cmd`]s (activate a tag) back.
//!
//! ROT-GAP(shell-ext-toplevel-list): window titles come from wlr-foreign-
//! toplevel-management only. ext-foreign-toplevel-list-v1 carries no
//! activated state and its handles cannot be matched to wlr handles, so it
//! adds nothing for a focused-title module.

use std::collections::HashMap;

use anyhow::{Context, Result};
use rot_ui::Waker;
use sctk::dispatch2::Dispatch2;
use sctk::output::{OutputHandler, OutputState};
use sctk::reexports::calloop::EventLoop;
use sctk::reexports::calloop::channel::{self, Channel, Sender};
use sctk::reexports::calloop_wayland_source::WaylandSource;
use sctk::reexports::client::globals::registry_queue_init;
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
use sctk::registry::{ProvidesRegistryState, RegistryState};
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
    /// Set by `done` events; the loop repaints the bars and clears it.
    pub dirty: bool,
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

/// What the UI thread asks of the protocol thread.
pub enum Cmd {
    /// Switch `output` to its `index`th tag.
    Activate { output: String, index: usize },
}

pub struct State {
    registry: RegistryState,
    output_state: OutputState,
    protos: Live,
    tx: Waker,
    exit: bool,
}

impl State {
    fn key_of(&self, o: &WlOutput) -> Option<String> {
        let i = self.output_state.info(o)?;
        i.name.or(i.description)
    }

    fn snapshot(&self) -> Protos {
        let mut outputs = HashMap::new();
        for o in self.output_state.outputs() {
            let Some(key) = self.key_of(&o) else { continue };
            outputs.insert(
                key,
                OutputView {
                    tags: self.protos.output_workspaces(&o).1,
                    title: self.protos.focused_title(&o),
                },
            );
        }
        Protos { outputs }
    }

    fn publish(&mut self) {
        if std::mem::take(&mut self.protos.dirty)
            && !self.tx.send(Msg::Protos(Box::new(self.snapshot())))
        {
            self.exit = true;
        }
    }

    fn command(&mut self, c: Cmd) {
        let Cmd::Activate { output, index } = c;
        let found = self
            .output_state
            .outputs()
            .find(|o| self.key_of(o).as_deref() == Some(output.as_str()));
        if let Some(o) = found
            && let Some(h) = self.protos.output_workspaces(&o).0.get(index)
        {
            self.protos.activate_workspace(h);
        }
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {
        self.protos.dirty = true;
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {
        self.protos.dirty = true;
    }
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {
        self.protos.dirty = true;
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    sctk::registry_handlers![OutputState];
}

sctk::delegate_registry!(State);
sctk::delegate_dispatch2!(State);

/// Start the protocol thread. `None` when neither module is wanted.
// ROT-GAP(shell-extra-protocols): a second Wayland connection only because
// rot-ui offers no way to bind these globals on its own connection.
pub fn spawn(waker: Waker, want_tags: bool, want_title: bool) -> Option<Sender<Cmd>> {
    if !want_tags && !want_title {
        return None;
    }
    let (tx, rx) = channel::channel::<Cmd>();
    let spawned = std::thread::Builder::new()
        .name("rot-shell-protocols".into())
        .spawn(move || {
            if let Err(e) = client(waker, rx, want_tags, want_title) {
                eprintln!("rot-shell: tags and titles unavailable: {e:#}");
            }
        });
    match spawned {
        Ok(_) => Some(tx),
        Err(e) => {
            eprintln!("rot-shell: cannot start the protocol thread: {e}");
            None
        }
    }
}

fn client(waker: Waker, rx: Channel<Cmd>, want_tags: bool, want_title: bool) -> Result<()> {
    let conn = Connection::connect_to_env().context("cannot connect to the compositor")?;
    let (globals, mut queue) =
        registry_queue_init::<State>(&conn).context("reading the Wayland registry")?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, State> =
        EventLoop::try_new().context("creating the event loop")?;
    let protos = Live {
        ws_mgr: want_tags
            .then(|| globals.bind(&qh, 1..=1, WsMgrData).ok())
            .flatten(),
        top_mgr: want_title
            .then(|| globals.bind(&qh, 1..=3, TopMgrData).ok())
            .flatten(),
        ..Live::default()
    };
    if want_tags && protos.ws_mgr.is_none() {
        eprintln!("rot-shell: tags module hidden: the compositor has no ext-workspace-v1");
    }
    if want_title && protos.top_mgr.is_none() {
        eprintln!(
            "rot-shell: title module hidden: the compositor has no wlr-foreign-toplevel-management"
        );
    }
    if protos.ws_mgr.is_none() && protos.top_mgr.is_none() {
        return Ok(());
    }
    let mut st = State {
        registry: RegistryState::new(&globals),
        output_state: OutputState::new(&globals, &qh),
        protos,
        tx: waker,
        exit: false,
    };
    event_loop
        .handle()
        .insert_source(rx, |ev, _, st: &mut State| {
            if let channel::Event::Msg(c) = ev {
                st.command(c);
            }
        })
        .map_err(|e| anyhow::anyhow!("command channel: {e}"))?;
    queue.roundtrip(&mut st).context("Wayland roundtrip")?;
    st.protos.dirty = true;
    st.publish();
    WaylandSource::new(conn.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|e| anyhow::anyhow!("adding the Wayland source: {e}"))?;
    while !st.exit {
        event_loop.dispatch(None, &mut st).context("event loop")?;
        st.publish();
        conn.flush().context("flushing to the compositor")?;
    }
    Ok(())
}
