use std::cell::RefCell;
use std::rc::Rc;

use rot_ui::{Waker, Wire, WlState};
use sctk::dispatch2::Dispatch2;
use sctk::reexports::client::protocol::wl_output::Transform as WlTransform;
use sctk::reexports::client::{Connection, Proxy, QueueHandle, WEnum};
use sctk::reexports::protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1,
    zwlr_output_configuration_v1::{self as config, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self as head, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self as manager, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self as mode, ZwlrOutputModeV1},
};
use smithay_client_toolkit as sctk;

use crate::live::Update;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub w: i32,
    pub h: i32,
    pub mhz: i32,
    pub preferred: bool,
}

impl Mode {
    pub fn label(&self) -> String {
        let hz = f64::from(self.mhz) / 1000.0;
        format!("{}x{} @ {:.2} Hz", self.w, self.h, hz)
    }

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
    pub const ROTATIONS: [Transform; 4] = [
        Transform::Normal,
        Transform::R90,
        Transform::R180,
        Transform::R270,
    ];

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

#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub name: String,
    pub make: String,
    pub model: String,
    pub description: String,
    pub enabled: bool,
    pub modes: Vec<Mode>,

    pub current: Option<usize>,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    pub transform: Transform,
}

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

pub enum Cmd {
    Apply {
        token: u64,
        cfg: Vec<HeadCfg>,
        test_first: bool,
    },
}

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

struct Inner {
    manager: Option<ZwlrOutputManagerV1>,
    serial: u32,
    heads: Vec<HeadData>,
    pending: Option<(u64, Pending)>,
    tx: Waker,
    qh: QueueHandle<WlState>,
}

pub struct Outputs(RefCell<Inner>);

impl Outputs {
    pub fn bind(wire: &mut Wire<'_>, waker: Waker) -> Option<Rc<Outputs>> {
        let qh = wire.queue();
        let manager = match wire.globals().bind(&qh, 1..=4, ManagerUd) {
            Ok(m) => m,
            Err(_) => {
                waker.send_latest(
                    "outputs",
                    Update::Outputs(Err("the compositor has no wlr-output-management".into())),
                );
                return None;
            }
        };
        let me = Rc::new(Outputs(RefCell::new(Inner {
            manager: Some(manager),
            serial: 0,
            heads: Vec::new(),
            pending: None,
            tx: waker,
            qh,
        })));
        wire.set_extra(me.clone());
        Some(me)
    }

    pub fn command(&self, c: Cmd) -> bool {
        let mut st = self.0.borrow_mut();
        if st.manager.is_none() {
            return false;
        }
        st.command(c);
        true
    }
}

impl Inner {
    fn publish(&mut self) {
        let list = self.heads.iter().map(HeadData::view).collect();
        self.tx.send_latest("outputs", Update::Outputs(Ok(list)));
    }

    fn fail(&mut self, e: &str) {
        self.tx
            .send_latest("outputs", Update::Outputs(Err(e.to_string())));
    }

    fn done(&mut self, token: u64, result: Result<(), String>) {
        self.pending = None;
        self.tx.send(Update::OutputsApplied { token, result });
    }

    fn configure(
        &self,
        qh: &QueueHandle<WlState>,
        cfg: &[HeadCfg],
        token: u64,
        stage: Stage,
    ) -> Result<ZwlrOutputConfigurationV1, String> {
        let mgr = self.manager.as_ref().ok_or("the compositor went away")?;
        let c = mgr.create_configuration(self.serial, qh, ConfigUd { token, stage });
        for h in &self.heads {
            let Some(want) = cfg.iter().find(|w| w.name == h.head.name) else {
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
        qh: &QueueHandle<WlState>,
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

    fn command(&mut self, c: Cmd) {
        let qh = self.qh.clone();
        let qh = &qh;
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
        qh: &QueueHandle<WlState>,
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

impl Dispatch2<ZwlrOutputManagerV1, WlState> for ManagerUd {
    fn event(
        &self,
        st: &mut WlState,
        _: &ZwlrOutputManagerV1,
        e: manager::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let Some(shared) = st.extra::<Outputs>() else {
            return;
        };
        let mut st = shared.0.borrow_mut();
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
                st.publish();
            }
            manager::Event::Finished => {
                st.manager = None;
                st.fail("the compositor stopped output management");
            }
            _ => {}
        }
    }

    sctk::reexports::client::event_created_child!(WlState, ZwlrOutputManagerV1, [
        manager::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, HeadUd),
    ]);
}

impl Dispatch2<ZwlrOutputHeadV1, WlState> for HeadUd {
    fn event(
        &self,
        st: &mut WlState,
        h: &ZwlrOutputHeadV1,
        e: head::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let Some(shared) = st.extra::<Outputs>() else {
            return;
        };
        let mut st = shared.0.borrow_mut();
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
                if let Some(i) = st.heads.iter().position(|d| &d.handle == h) {
                    for m in st.heads.remove(i).modes {
                        if m.handle.version() >= 3 {
                            m.handle.release();
                        }
                    }
                }
                if h.version() >= 3 {
                    h.release();
                }
            }
            _ => {}
        }
    }

    sctk::reexports::client::event_created_child!(WlState, ZwlrOutputHeadV1, [
        head::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ModeUd),
    ]);
}

impl Dispatch2<ZwlrOutputModeV1, WlState> for ModeUd {
    fn event(
        &self,
        st: &mut WlState,
        m: &ZwlrOutputModeV1,
        e: mode::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
        let Some(shared) = st.extra::<Outputs>() else {
            return;
        };
        let mut st = shared.0.borrow_mut();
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
            mode::Event::Finished => {
                for h in &mut st.heads {
                    h.modes.retain(|d| &d.handle != m);
                    if h.current.as_ref() == Some(m) {
                        h.current = None;
                    }
                }
                if m.version() >= 3 {
                    m.release();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch2<ZwlrOutputConfigurationV1, WlState> for ConfigUd {
    fn event(
        &self,
        st: &mut WlState,
        obj: &ZwlrOutputConfigurationV1,
        e: config::Event,
        _: &Connection,
        qh: &QueueHandle<WlState>,
    ) {
        let Some(shared) = st.extra::<Outputs>() else {
            return;
        };
        let mut st = shared.0.borrow_mut();
        let result = match e {
            config::Event::Succeeded => Ok(()),
            config::Event::Failed => Err("rot-wm refused this configuration".to_string()),
            config::Event::Cancelled => Err("the outputs changed meanwhile; try again".to_string()),
            _ => return,
        };
        st.config_result(obj, self, qh, result);
    }
}

impl Dispatch2<ZwlrOutputConfigurationHeadV1, WlState> for ConfigHeadUd {
    fn event(
        &self,
        _: &mut WlState,
        _: &ZwlrOutputConfigurationHeadV1,
        _: sctk::reexports::protocols_wlr::output_management::v1::client::zwlr_output_configuration_head_v1::Event,
        _: &Connection,
        _: &QueueHandle<WlState>,
    ) {
    }
}
