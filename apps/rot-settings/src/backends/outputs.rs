//! Displays: a wlr-output-management-v1 client (rot-wm serves it).
//!
//! rot-ui owns Settings' Wayland connection and has no place for protocols
//! it does not know, so this runs on a second connection in its own thread,
//! the same way rot-shell's proto.rs does: the thread publishes the heads to
//! the UI thread through rot-ui's `Waker` and takes [`Cmd`]s back.
//!
//! ROT-GAP(shell-extra-protocols): a second Wayland connection only
//! because rot-ui offers no way to bind these globals on its own connection
//! (the same limitation as in rot-shell's proto.rs).

use anyhow::{Context, Result};
use rot_ui::Waker;
use sctk::dispatch2::Dispatch2;
use sctk::reexports::calloop::EventLoop;
use sctk::reexports::calloop::channel::{self, Channel, Sender};
use sctk::reexports::calloop_wayland_source::WaylandSource;
use sctk::reexports::client::globals::registry_queue_init;
use sctk::reexports::client::protocol::wl_output::Transform as WlTransform;
use sctk::reexports::client::{Connection, QueueHandle, WEnum};
use sctk::reexports::protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1,
    zwlr_output_configuration_v1::{self as config, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self as head, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self as manager, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self as mode, ZwlrOutputModeV1},
};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit as sctk;

use crate::live::Update;

/// A mode as advertised: size in px, refresh in mHz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub w: i32,
    pub h: i32,
    pub mhz: i32,
    pub preferred: bool,
}

impl Mode {
    /// "2560x1440 @ 143.97 Hz".
    pub fn label(&self) -> String {
        let hz = f64::from(self.mhz) / 1000.0;
        format!("{}x{} @ {:.2} Hz", self.w, self.h, hz)
    }

    /// The `mode = "WxH@Hz"` string of wm.toml.
    pub fn config_string(&self) -> String {
        let hz = format!("{:.3}", f64::from(self.mhz) / 1000.0);
        let hz = hz.trim_end_matches('0').trim_end_matches('.');
        format!("{}x{}@{hz}", self.w, self.h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transform {
    Normal,
    R90,
    R180,
    R270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl Transform {
    /// The four the page offers.
    pub const ROTATIONS: [Transform; 4] = [
        Transform::Normal,
        Transform::R90,
        Transform::R180,
        Transform::R270,
    ];

    /// The name wm.toml uses.
    pub fn name(self) -> &'static str {
        match self {
            Transform::Normal => "normal",
            Transform::R90 => "90",
            Transform::R180 => "180",
            Transform::R270 => "270",
            Transform::Flipped => "flipped",
            Transform::Flipped90 => "flipped-90",
            Transform::Flipped180 => "flipped-180",
            Transform::Flipped270 => "flipped-270",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Transform::Normal => "Normal",
            Transform::R90 => "90\u{b0}",
            Transform::R180 => "180\u{b0}",
            Transform::R270 => "270\u{b0}",
            Transform::Flipped => "Flipped",
            Transform::Flipped90 => "Flipped 90\u{b0}",
            Transform::Flipped180 => "Flipped 180\u{b0}",
            Transform::Flipped270 => "Flipped 270\u{b0}",
        }
    }

    fn from_wl(t: WlTransform) -> Transform {
        match t {
            WlTransform::_90 => Transform::R90,
            WlTransform::_180 => Transform::R180,
            WlTransform::_270 => Transform::R270,
            WlTransform::Flipped => Transform::Flipped,
            WlTransform::Flipped90 => Transform::Flipped90,
            WlTransform::Flipped180 => Transform::Flipped180,
            WlTransform::Flipped270 => Transform::Flipped270,
            _ => Transform::Normal,
        }
    }

    fn to_wl(self) -> WlTransform {
        match self {
            Transform::Normal => WlTransform::Normal,
            Transform::R90 => WlTransform::_90,
            Transform::R180 => WlTransform::_180,
            Transform::R270 => WlTransform::_270,
            Transform::Flipped => WlTransform::Flipped,
            Transform::Flipped90 => WlTransform::Flipped90,
            Transform::Flipped180 => WlTransform::Flipped180,
            Transform::Flipped270 => WlTransform::Flipped270,
        }
    }
}

/// One output (a "head" of the protocol).
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub name: String,
    pub make: String,
    pub model: String,
    pub description: String,
    pub enabled: bool,
    pub modes: Vec<Mode>,
    /// Index into `modes`.
    pub current: Option<usize>,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    pub transform: Transform,
}

/// What one head should look like.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadCfg {
    pub name: String,
    pub enabled: bool,
    pub mode: Option<Mode>,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    pub transform: Transform,
}

impl HeadCfg {
    /// The configuration a head has now.
    pub fn of(h: &Head) -> HeadCfg {
        HeadCfg {
            name: h.name.clone(),
            enabled: h.enabled,
            mode: h.current.and_then(|i| h.modes.get(i)).copied(),
            scale: h.scale,
            x: h.x,
            y: h.y,
            transform: h.transform,
        }
    }
}

/// What the UI thread asks of the protocol thread.
pub enum Cmd {
    /// Check `cfg` with `test`, then (`test_first`) apply it; a revert
    /// skips the test. The outcome comes back as
    /// [`Update::OutputsApplied`] with `token`.
    Apply {
        token: u64,
        cfg: Vec<HeadCfg>,
        test_first: bool,
    },
}

// -- protocol state -------------------------------------------------------

struct ManagerUd;
struct HeadUd;
struct ModeUd;
struct ConfigUd {
    token: u64,
    stage: Stage,
}
struct ConfigHeadUd;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Test,
    Apply,
}

struct ModeData {
    handle: ZwlrOutputModeV1,
    mode: Mode,
}

struct HeadData {
    handle: ZwlrOutputHeadV1,
    head: Head,
    modes: Vec<ModeData>,
    current: Option<ZwlrOutputModeV1>,
}

impl HeadData {
    fn view(&self) -> Head {
        let mut h = self.head.clone();
        h.modes = self.modes.iter().map(|m| m.mode).collect();
        h.current = self
            .current
            .as_ref()
            .and_then(|c| self.modes.iter().position(|m| &m.handle == c));
        h
    }
}

struct Pending {
    cfg: Vec<HeadCfg>,
    apply_after_test: bool,
}

struct State {
    registry: RegistryState,
    manager: Option<ZwlrOutputManagerV1>,
    serial: u32,
    heads: Vec<HeadData>,
    pending: Option<(u64, Pending)>,
    dirty: bool,
    tx: Waker,
    exit: bool,
}

impl State {
    fn publish(&mut self) {
        if std::mem::take(&mut self.dirty) {
            let list = self.heads.iter().map(HeadData::view).collect();
            if !self.tx.send(Update::Outputs(Ok(list))) {
                self.exit = true;
            }
        }
    }

    fn fail(&mut self, e: &str) {
        self.exit |= !self.tx.send(Update::Outputs(Err(e.to_string())));
    }

    fn done(&mut self, token: u64, result: Result<(), String>) {
        self.pending = None;
        self.exit |= !self.tx.send(Update::OutputsApplied { token, result });
    }

    /// Build a configuration object for `cfg` against the current serial.
    fn configure(
        &self,
        qh: &QueueHandle<State>,
        cfg: &[HeadCfg],
        token: u64,
        stage: Stage,
    ) -> Result<ZwlrOutputConfigurationV1, String> {
        let mgr = self.manager.as_ref().ok_or("the compositor went away")?;
        let c = mgr.create_configuration(self.serial, qh, ConfigUd { token, stage });
        for h in &self.heads {
            let Some(want) = cfg.iter().find(|w| w.name == h.head.name) else {
                // Every head must be configured; leave it as it is.
                let now = HeadCfg::of(&h.view());
                Self::set_head(&c, h, &now, qh)?;
                continue;
            };
            Self::set_head(&c, h, want, qh)?;
        }
        Ok(c)
    }

    fn set_head(
        c: &ZwlrOutputConfigurationV1,
        h: &HeadData,
        want: &HeadCfg,
        qh: &QueueHandle<State>,
    ) -> Result<(), String> {
        if !want.enabled {
            c.disable_head(&h.handle);
            return Ok(());
        }
        let ch = c.enable_head(&h.handle, qh, ConfigHeadUd);
        if let Some(m) = want.mode {
            let found = h
                .modes
                .iter()
                .find(|x| x.mode.w == m.w && x.mode.h == m.h && x.mode.mhz == m.mhz);
            let found =
                found.ok_or_else(|| format!("{} does not offer {}", h.head.name, m.label()))?;
            ch.set_mode(&found.handle);
        }
        ch.set_scale(want.scale);
        ch.set_position(want.x, want.y);
        ch.set_transform(want.transform.to_wl());
        Ok(())
    }

    fn command(&mut self, qh: &QueueHandle<State>, c: Cmd) {
        let Cmd::Apply {
            token,
            cfg,
            test_first,
        } = c;
        let stage = if test_first {
            Stage::Test
        } else {
            Stage::Apply
        };
        match self.configure(qh, &cfg, token, stage) {
            Ok(obj) => {
                if test_first {
                    obj.test();
                } else {
                    obj.apply();
                }
                self.pending = Some((
                    token,
                    Pending {
                        cfg,
                        apply_after_test: test_first,
                    },
                ));
            }
            Err(e) => self.done(token, Err(e)),
        }
    }

    fn config_result(
        &mut self,
        obj: &ZwlrOutputConfigurationV1,
        ud: &ConfigUd,
        qh: &QueueHandle<State>,
        result: Result<(), String>,
    ) {
        obj.destroy();
        let Some((token, p)) = self.pending.take() else {
            return;
        };
        if token != ud.token {
            self.pending = Some((token, p));
            return;
        }
        match (ud.stage, result) {
            (Stage::Test, Ok(())) if p.apply_after_test => {
                match self.configure(qh, &p.cfg, token, Stage::Apply) {
                    Ok(o) => {
                        o.apply();
                        self.pending = Some((
                            token,
                            Pending {
                                cfg: p.cfg,
                                apply_after_test: false,
                            },
                        ));
                    }
                    Err(e) => self.done(token, Err(e)),
                }
            }
            (_, r) => self.done(token, r),
        }
    }
}

impl Dispatch2<ZwlrOutputManagerV1, State> for ManagerUd {
    fn event(
        &self,
        st: &mut State,
        _: &ZwlrOutputManagerV1,
        e: manager::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match e {
            manager::Event::Head { head } => st.heads.push(HeadData {
                handle: head,
                head: Head {
                    name: String::new(),
                    make: String::new(),
                    model: String::new(),
                    description: String::new(),
                    enabled: false,
                    modes: vec![],
                    current: None,
                    scale: 1.0,
                    x: 0,
                    y: 0,
                    transform: Transform::Normal,
                },
                modes: vec![],
                current: None,
            }),
            manager::Event::Done { serial } => {
                st.serial = serial;
                st.dirty = true;
            }
            manager::Event::Finished => {
                st.manager = None;
                st.fail("the compositor stopped output management");
            }
            _ => {}
        }
    }

    sctk::reexports::client::event_created_child!(State, ZwlrOutputManagerV1, [
        manager::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, HeadUd),
    ]);
}

impl Dispatch2<ZwlrOutputHeadV1, State> for HeadUd {
    fn event(
        &self,
        st: &mut State,
        h: &ZwlrOutputHeadV1,
        e: head::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(d) = st.heads.iter_mut().find(|d| &d.handle == h) else {
            return;
        };
        match e {
            head::Event::Name { name } => d.head.name = name,
            head::Event::Description { description } => d.head.description = description,
            head::Event::Make { make } => d.head.make = make,
            head::Event::Model { model } => d.head.model = model,
            head::Event::Mode { mode } => d.modes.push(ModeData {
                handle: mode,
                mode: Mode {
                    w: 0,
                    h: 0,
                    mhz: 0,
                    preferred: false,
                },
            }),
            head::Event::Enabled { enabled } => d.head.enabled = enabled != 0,
            head::Event::CurrentMode { mode } => d.current = Some(mode),
            head::Event::Position { x, y } => {
                d.head.x = x;
                d.head.y = y;
            }
            head::Event::Transform {
                transform: WEnum::Value(t),
            } => d.head.transform = Transform::from_wl(t),
            head::Event::Scale { scale } => d.head.scale = scale,
            head::Event::Finished => {
                st.heads.retain(|d| &d.handle != h);
                st.dirty = true;
                h.release();
            }
            _ => {}
        }
    }

    sctk::reexports::client::event_created_child!(State, ZwlrOutputHeadV1, [
        head::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ModeUd),
    ]);
}

impl Dispatch2<ZwlrOutputModeV1, State> for ModeUd {
    fn event(
        &self,
        st: &mut State,
        m: &ZwlrOutputModeV1,
        e: mode::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(d) = st
            .heads
            .iter_mut()
            .flat_map(|h| h.modes.iter_mut())
            .find(|d| &d.handle == m)
        else {
            return;
        };
        match e {
            mode::Event::Size { width, height } => {
                d.mode.w = width;
                d.mode.h = height;
            }
            mode::Event::Refresh { refresh } => d.mode.mhz = refresh,
            mode::Event::Preferred => d.mode.preferred = true,
            _ => {}
        }
    }
}

impl Dispatch2<ZwlrOutputConfigurationV1, State> for ConfigUd {
    fn event(
        &self,
        st: &mut State,
        obj: &ZwlrOutputConfigurationV1,
        e: config::Event,
        _: &Connection,
        qh: &QueueHandle<State>,
    ) {
        let result = match e {
            config::Event::Succeeded => Ok(()),
            config::Event::Failed => Err("rot-wm refused this configuration".to_string()),
            config::Event::Cancelled => Err("the outputs changed meanwhile; try again".to_string()),
            _ => return,
        };
        st.config_result(obj, self, qh, result);
    }
}

impl Dispatch2<ZwlrOutputConfigurationHeadV1, State> for ConfigHeadUd {
    fn event(
        &self,
        _: &mut State,
        _: &ZwlrOutputConfigurationHeadV1,
        _: sctk::reexports::protocols_wlr::output_management::v1::client::zwlr_output_configuration_head_v1::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    sctk::registry_handlers![];
}

sctk::delegate_registry!(State);
sctk::delegate_dispatch2!(State);

/// Start the protocol thread; the sender takes [`Cmd`]s.
pub fn spawn(waker: Waker) -> Option<Sender<Cmd>> {
    let (tx, rx) = channel::channel::<Cmd>();
    let w = waker.clone();
    let spawned = std::thread::Builder::new()
        .name("rot-settings-outputs".into())
        .spawn(move || {
            if let Err(e) = client(waker, rx) {
                eprintln!("rot-settings: displays unavailable: {e:#}");
                w.send(Update::Outputs(Err(format!("{e:#}"))));
            }
        });
    match spawned {
        Ok(_) => Some(tx),
        Err(e) => {
            eprintln!("rot-settings: cannot start the outputs thread: {e}");
            None
        }
    }
}

fn client(waker: Waker, rx: Channel<Cmd>) -> Result<()> {
    let conn = Connection::connect_to_env().context("cannot connect to the compositor")?;
    let (globals, mut queue) =
        registry_queue_init::<State>(&conn).context("reading the Wayland registry")?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, State> =
        EventLoop::try_new().context("creating the event loop")?;
    let manager = globals
        .bind(&qh, 1..=4, ManagerUd)
        .map_err(|_| anyhow::anyhow!("the compositor has no wlr-output-management"))?;
    let mut st = State {
        registry: RegistryState::new(&globals),
        manager: Some(manager),
        serial: 0,
        heads: Vec::new(),
        pending: None,
        dirty: false,
        tx: waker,
        exit: false,
    };
    let qh2 = qh.clone();
    event_loop
        .handle()
        .insert_source(rx, move |ev, _, st: &mut State| {
            if let channel::Event::Msg(c) = ev {
                st.command(&qh2, c);
            }
        })
        .map_err(|e| anyhow::anyhow!("command channel: {e}"))?;
    queue.roundtrip(&mut st).context("Wayland roundtrip")?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_strings() {
        let m = Mode {
            w: 2560,
            h: 1440,
            mhz: 143_972,
            preferred: false,
        };
        assert_eq!(m.label(), "2560x1440 @ 143.97 Hz");
        assert_eq!(m.config_string(), "2560x1440@143.972");
        let m = Mode { mhz: 60_000, ..m };
        assert_eq!(m.config_string(), "2560x1440@60");
    }

    #[test]
    fn transforms_round_trip_through_names_and_wayland() {
        for t in Transform::ROTATIONS {
            assert_eq!(Transform::from_wl(t.to_wl()), t);
        }
        assert_eq!(Transform::R90.name(), "90");
        assert_eq!(Transform::Flipped270.name(), "flipped-270");
    }
}
