//! `wlr-output-management-unstable-v1` v4: wdisplays, kanshi, wlr-randr.
//!
//! Heads are Rot's outputs; each manager gets the full state on bind and
//! a new serial (with only the changed events) whenever an output is
//! added, removed or reconfigured ([`refresh`], called from
//! `Rot::outputs_changed`). A configuration is checked as a whole by
//! [`validate`] (pure, unit-tested) before anything is touched; `test`
//! stops there, `apply` then sets every head and on any failure restores
//! the previous settings of the heads it already changed. Applied
//! settings live until the next config reload (`wm.toml` stays the
//! persistent source). Heads can be disabled and enabled again (the
//! backend keeps switched-off displays as disabled heads); a
//! configuration that disables every head fails. Sandboxed clients
//! cannot bind it.

use std::collections::HashMap;
use std::sync::Mutex;

use smithay::output::{Mode as WlMode, Output};
use smithay::reexports::wayland_protocols_wlr::output_management::v1::server::{
    zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
    zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::wl_output::Transform as WlTransform;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};
use smithay::utils::Transform;
use tracing::{info, warn};

use crate::backend::OutputSettings;
use crate::config::{ModeSpec, VrrMode};
use crate::state::Rot;

const VERSION: u32 = 4;

/// A mode as advertised: size in px, refresh in mHz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeInfo {
    pub w: i32,
    pub h: i32,
    pub mhz: i32,
}

impl From<WlMode> for ModeInfo {
    fn from(m: WlMode) -> Self {
        ModeInfo {
            w: m.size.w,
            h: m.size.h,
            mhz: m.refresh,
        }
    }
}

/// One head's requested configuration (from a configuration object).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeadRequest {
    pub enabled: bool,
    pub mode: Option<ModeInfo>,
    pub custom_mode: Option<ModeInfo>,
    pub position: Option<(i32, i32)>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
    pub adaptive_sync: Option<bool>,
}

/// Why a configuration cannot be applied.
#[derive(Clone, Debug, PartialEq)]
pub enum Invalid {
    /// The client did not configure every head (protocol error).
    Unconfigured(String),
    /// Valid protocol, but not something Rot can do: `failed`.
    Failed(String),
}

/// Check a whole configuration against the current heads (name → modes).
/// Returns the settings each head gets.
pub fn validate(
    heads: &[(String, Vec<ModeInfo>, OutputSettings)],
    req: &HashMap<String, HeadRequest>,
) -> Result<Vec<(String, OutputSettings)>, Invalid> {
    let mut out = Vec::new();
    for (name, modes, cur) in heads {
        let Some(r) = req.get(name) else {
            return Err(Invalid::Unconfigured(name.clone()));
        };
        let mut s = *cur;
        s.enabled = r.enabled;
        if !r.enabled {
            out.push((name.clone(), s));
            continue;
        }
        if let Some(m) = r.mode.or(r.custom_mode) {
            // Custom modes must match an advertised mode (±1 Hz):
            // Rot does not generate CVT timings.
            let ok = modes
                .iter()
                .any(|x| x.w == m.w && x.h == m.h && (m.mhz == 0 || (x.mhz - m.mhz).abs() <= 1000));
            if !ok {
                return Err(Invalid::Failed(format!(
                    "{name}: mode {}x{}@{:.3} is not offered by the display",
                    m.w,
                    m.h,
                    f64::from(m.mhz) / 1000.0
                )));
            }
            s.mode = Some(ModeSpec {
                width: m.w as u16,
                height: m.h as u16,
                refresh: (m.mhz > 0).then(|| f64::from(m.mhz) / 1000.0),
            });
        }
        if let Some(sc) = r.scale {
            if !(0.25..=8.0).contains(&sc) {
                return Err(Invalid::Failed(format!(
                    "{name}: scale {sc} outside 0.25..=8"
                )));
            }
            s.scale = sc;
        }
        if let Some(t) = r.transform {
            s.transform = t;
        }
        if let Some(p) = r.position {
            s.position = Some(p);
        }
        if let Some(a) = r.adaptive_sync {
            s.vrr = if a { VrrMode::On } else { VrrMode::Off };
        }
        out.push((name.clone(), s));
    }
    if let Some(extra) = req.keys().find(|n| !heads.iter().any(|(h, ..)| h == *n)) {
        return Err(Invalid::Failed(format!("{extra}: no such output")));
    }
    if !out.iter().any(|(_, s)| s.enabled) {
        return Err(Invalid::Failed(
            "at least one output must stay enabled".into(),
        ));
    }
    Ok(out)
}

/// What a manager was last told about one head.
#[derive(Clone, Debug, PartialEq)]
struct HeadState {
    enabled: bool,
    modes: Vec<ModeInfo>,
    current: Option<ModeInfo>,
    preferred: Option<ModeInfo>,
    position: (i32, i32),
    transform: Transform,
    scale: f64,
    vrr: bool,
    description: String,
    physical: (i32, i32),
}

struct Head {
    name: String,
    handle: ZwlrOutputHeadV1,
    modes: Vec<(ZwlrOutputModeV1, ModeInfo)>,
    sent: HeadState,
}

struct Manager {
    handle: ZwlrOutputManagerV1,
    heads: Vec<Head>,
    /// Has received its initial state (with the current serial).
    initialized: bool,
}

pub struct OutputManagement {
    managers: Vec<Manager>,
    serial: u32,
}

impl OutputManagement {
    pub fn new(dh: &DisplayHandle) -> OutputManagement {
        dh.create_global::<Rot, ZwlrOutputManagerV1, ()>(VERSION, ());
        OutputManagement {
            managers: Vec::new(),
            serial: 1,
        }
    }
}

fn head_state(rot: &Rot, o: &Output) -> HeadState {
    let g = rot.c.space.output_geometry(o).unwrap_or_default();
    let p = o.physical_properties();
    HeadState {
        enabled: true,
        modes: o.modes().into_iter().map(ModeInfo::from).collect(),
        current: o.current_mode().map(ModeInfo::from),
        preferred: o.preferred_mode().map(ModeInfo::from),
        position: (g.loc.x, g.loc.y),
        transform: o.current_transform(),
        scale: o.current_scale().fractional_scale(),
        vrr: rot
            .c
            .outputs
            .iter()
            .find(|e| &e.output == o)
            .is_some_and(|e| e.vrr != VrrMode::Off),
        description: o.description(),
        physical: (p.size.w, p.size.h),
    }
}

fn off_state(h: &crate::backend::OffHead) -> HeadState {
    HeadState {
        enabled: false,
        modes: h.modes.clone(),
        current: None,
        preferred: h.preferred,
        position: (0, 0),
        transform: Transform::Normal,
        scale: 1.0,
        vrr: false,
        description: h.description.clone(),
        physical: h.physical,
    }
}

fn wl_transform(t: Transform) -> WlTransform {
    match t {
        Transform::Normal => WlTransform::Normal,
        Transform::_90 => WlTransform::_90,
        Transform::_180 => WlTransform::_180,
        Transform::_270 => WlTransform::_270,
        Transform::Flipped => WlTransform::Flipped,
        Transform::Flipped90 => WlTransform::Flipped90,
        Transform::Flipped180 => WlTransform::Flipped180,
        Transform::Flipped270 => WlTransform::Flipped270,
    }
}

fn from_wl_transform(t: WlTransform) -> Option<Transform> {
    Some(match t {
        WlTransform::Normal => Transform::Normal,
        WlTransform::_90 => Transform::_90,
        WlTransform::_180 => Transform::_180,
        WlTransform::_270 => Transform::_270,
        WlTransform::Flipped => Transform::Flipped,
        WlTransform::Flipped90 => Transform::Flipped90,
        WlTransform::Flipped180 => Transform::Flipped180,
        WlTransform::Flipped270 => Transform::Flipped270,
        _ => return None,
    })
}

/// Send `now` for one head (everything if `old` is None).
fn send_head(
    dh: &DisplayHandle,
    client: &Client,
    head: &mut Head,
    old: Option<&HeadState>,
    now: &HeadState,
) {
    let h = &head.handle;
    if old.is_none() {
        h.name(head.name.clone());
        h.description(now.description.clone());
        if now.physical.0 > 0 && now.physical.1 > 0 {
            h.physical_size(now.physical.0, now.physical.1);
        }
    }
    if old.is_none_or(|o| o.enabled != now.enabled) {
        h.enabled(i32::from(now.enabled));
    }
    if old.is_none_or(|o| o.modes != now.modes || o.preferred != now.preferred) {
        for (m, _) in head.modes.drain(..) {
            m.finished();
        }
        for mi in &now.modes {
            let Ok(m) = client.create_resource::<ZwlrOutputModeV1, ModeInfo, Rot>(
                dh,
                h.version().min(3),
                *mi,
            ) else {
                continue;
            };
            h.mode(&m);
            m.size(mi.w, mi.h);
            if mi.mhz > 0 {
                m.refresh(mi.mhz);
            }
            if Some(*mi) == now.preferred {
                m.preferred();
            }
            head.modes.push((m, *mi));
        }
    }
    if !now.enabled {
        // A disabled head has no current mode, position or scale.
        return;
    }
    // Everything is new to a client that saw the head disabled.
    let old = old.filter(|o| o.enabled);
    let modes_resent = old.is_none_or(|o| o.modes != now.modes || o.preferred != now.preferred);
    if (modes_resent || old.is_none_or(|o| o.current != now.current))
        && let Some(c) = now.current
        && let Some((m, _)) = head.modes.iter().find(|(_, i)| *i == c)
    {
        h.current_mode(m);
    }
    if old.is_none_or(|o| o.position != now.position) {
        h.position(now.position.0, now.position.1);
    }
    if old.is_none_or(|o| o.transform != now.transform) {
        h.transform(wl_transform(now.transform));
    }
    if old.is_none_or(|o| o.scale != now.scale) {
        h.scale(now.scale);
    }
    if h.version() >= 4 && old.is_none_or(|o| o.vrr != now.vrr) {
        h.adaptive_sync(if now.vrr {
            zwlr_output_head_v1::AdaptiveSyncState::Enabled
        } else {
            zwlr_output_head_v1::AdaptiveSyncState::Disabled
        });
    }
}

/// Bring every manager up to date with the outputs; new serial + done
/// when anything changed.
pub fn refresh(rot: &mut Rot) {
    if rot.c.outman.managers.is_empty() {
        return;
    }
    let outputs: Vec<(String, HeadState)> = rot
        .c
        .outputs
        .iter()
        .map(|e| (e.output.name(), head_state(rot, &e.output)))
        .chain(
            rot.c
                .heads_off
                .iter()
                .map(|h| (h.name.clone(), off_state(h))),
        )
        .collect();
    let dh = rot.c.dh.clone();
    let om = &mut rot.c.outman;
    let mut any = false;
    let mut changed_managers = Vec::new();
    for (mi, m) in om.managers.iter_mut().enumerate() {
        let Some(client) = m.handle.client() else {
            continue;
        };
        let mut changed = false;
        m.heads.retain(|h| {
            let keep = outputs.iter().any(|(n, _)| *n == h.name);
            if !keep {
                for (md, _) in &h.modes {
                    md.finished();
                }
                h.handle.finished();
                changed = true;
            }
            keep
        });
        for (name, now) in &outputs {
            match m.heads.iter_mut().find(|h| &h.name == name) {
                Some(h) if &h.sent == now => {}
                Some(h) => {
                    let old = h.sent.clone();
                    send_head(&dh, &client, h, Some(&old), now);
                    h.sent = now.clone();
                    changed = true;
                }
                None => {
                    let Ok(handle) = client.create_resource::<ZwlrOutputHeadV1, (), Rot>(
                        &dh,
                        m.handle.version(),
                        (),
                    ) else {
                        continue;
                    };
                    m.handle.head(&handle);
                    let mut h = Head {
                        name: name.clone(),
                        handle,
                        modes: Vec::new(),
                        sent: now.clone(),
                    };
                    send_head(&dh, &client, &mut h, None, now);
                    m.heads.push(h);
                    changed = true;
                }
            }
        }
        if !m.initialized {
            // First state for a new client: the current serial, so other
            // clients' pending configurations stay valid.
            m.initialized = true;
            m.handle.done(om.serial);
        } else if changed {
            any = true;
            changed_managers.push(mi);
        }
    }
    if any {
        om.serial = om.serial.wrapping_add(1).max(1);
        for mi in changed_managers {
            if let Some(m) = om.managers.get(mi) {
                m.handle.done(om.serial);
            }
        }
    }
}

// ---- configuration objects ----------------------------------------------

pub struct ConfigData {
    serial: u32,
    state: Mutex<ConfigState>,
}

#[derive(Default)]
struct ConfigState {
    used: bool,
    heads: HashMap<String, HeadRequest>,
}

/// User data of a configuration head: its configuration's state + name.
pub struct ConfigHeadData {
    name: String,
    req: Mutex<HeadRequest>,
    config: ZwlrOutputConfigurationV1,
}

fn head_name(rot: &Rot, head: &ZwlrOutputHeadV1) -> Option<String> {
    rot.c.outman.managers.iter().find_map(|m| {
        m.heads
            .iter()
            .find(|h| &h.handle == head)
            .map(|h| h.name.clone())
    })
}

fn run_config(rot: &mut Rot, cfg: &ZwlrOutputConfigurationV1, data: &ConfigData, apply: bool) {
    let Ok(mut st) = data.state.lock() else {
        return;
    };
    if st.used {
        cfg.post_error(
            zwlr_output_configuration_v1::Error::AlreadyUsed,
            "configuration already applied or tested",
        );
        return;
    }
    st.used = true;
    if data.serial != rot.c.outman.serial {
        cfg.cancelled();
        return;
    }
    let off = rot.c.heads_off.iter().map(|h| {
        let s = OutputSettings {
            enabled: false,
            ..rot.c.output_settings(&h.name)
        };
        (h.name.clone(), h.modes.clone(), s)
    });
    let heads: Vec<(String, Vec<ModeInfo>, OutputSettings)> = rot
        .c
        .outputs
        .iter()
        .map(|e| {
            let name = e.output.name();
            let s = rot.c.output_settings(&name);
            let s = OutputSettings {
                position: s.position.or_else(|| {
                    rot.c
                        .space
                        .output_geometry(&e.output)
                        .map(|g| (g.loc.x, g.loc.y))
                }),
                ..s
            };
            (
                name,
                e.output.modes().into_iter().map(ModeInfo::from).collect(),
                s,
            )
        })
        .chain(off)
        .collect();
    let plan = match validate(&heads, &st.heads) {
        Ok(p) => p,
        Err(Invalid::Unconfigured(n)) => {
            cfg.post_error(
                zwlr_output_configuration_v1::Error::UnconfiguredHead,
                format!("head {n} not configured"),
            );
            return;
        }
        Err(Invalid::Failed(e)) => {
            info!("output configuration refused: {e}");
            cfg.failed();
            return;
        }
    };
    drop(st);
    if !apply {
        cfg.succeeded();
        return;
    }
    let previous: Vec<(String, OutputSettings)> =
        heads.iter().map(|(n, _, s)| (n.clone(), *s)).collect();
    // Switch heads on and off first (outputs come and go), then set the
    // remaining settings of enabled ones.
    for (name, s) in &plan {
        rot.c.output_runtime.insert(name.clone(), *s);
    }
    crate::backend::sync_enabled(rot);
    let mut done: Vec<String> = Vec::new();
    for (name, s) in &plan {
        let Some(o) = rot
            .c
            .outputs
            .iter()
            .find(|e| &e.output.name() == name)
            .map(|e| e.output.clone())
        else {
            continue;
        };
        rot.c.output_runtime.insert(name.clone(), *s);
        if let Err(e) = crate::backend::apply_output_settings(rot, &o, s) {
            warn!(output = %name, "output configuration failed, restoring: {e}");
            for n in done.iter().chain(std::iter::once(name)) {
                if let Some((_, p)) = previous.iter().find(|(pn, _)| pn == n) {
                    rot.c.output_runtime.insert(n.clone(), *p);
                    if let Some(o) = rot
                        .c
                        .outputs
                        .iter()
                        .find(|e| &e.output.name() == n)
                        .map(|e| e.output.clone())
                    {
                        let _ = crate::backend::apply_output_settings(rot, &o, p);
                    }
                }
            }
            crate::backend::sync_enabled(rot);
            cfg.failed();
            rot.outputs_changed();
            return;
        }
        done.push(name.clone());
    }
    info!(heads = plan.len(), "output configuration applied");
    cfg.succeeded();
    rot.outputs_changed();
}

impl GlobalDispatch<ZwlrOutputManagerV1, ()> for Rot {
    fn bind(
        rot: &mut Rot,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrOutputManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Rot>,
    ) {
        let handle = init.init(resource, ());
        rot.c.outman.managers.push(Manager {
            handle: handle.clone(),
            heads: Vec::new(),
            initialized: false,
        });
        refresh(rot);
    }

    fn can_view(client: Client, _data: &()) -> bool {
        crate::protocols::unrestricted(&client)
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for Rot {
    fn request(
        rot: &mut Rot,
        _client: &Client,
        manager: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Rot>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                init.init(
                    id,
                    ConfigData {
                        serial,
                        state: Mutex::new(ConfigState::default()),
                    },
                );
            }
            zwlr_output_manager_v1::Request::Stop => {
                rot.c.outman.managers.retain(|m| &m.handle != manager);
                manager.finished();
            }
            _ => {}
        }
    }

    fn destroyed(rot: &mut Rot, _client: ClientId, manager: &ZwlrOutputManagerV1, _data: &()) {
        rot.c.outman.managers.retain(|m| &m.handle != manager);
    }
}

impl Dispatch<ZwlrOutputHeadV1, ()> for Rot {
    fn request(
        _rot: &mut Rot,
        _client: &Client,
        _head: &ZwlrOutputHeadV1,
        _request: zwlr_output_head_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
        // release: the destructor handles it.
    }

    fn destroyed(rot: &mut Rot, _client: ClientId, head: &ZwlrOutputHeadV1, _data: &()) {
        for m in &mut rot.c.outman.managers {
            m.heads.retain(|h| &h.handle != head);
        }
    }
}

impl Dispatch<ZwlrOutputModeV1, ModeInfo> for Rot {
    fn request(
        _rot: &mut Rot,
        _client: &Client,
        _mode: &ZwlrOutputModeV1,
        _request: zwlr_output_mode_v1::Request,
        _data: &ModeInfo,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, ConfigData> for Rot {
    fn request(
        rot: &mut Rot,
        _client: &Client,
        cfg: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        data: &ConfigData,
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Rot>,
    ) {
        use zwlr_output_configuration_v1::Request as R;
        let used = data.state.lock().is_ok_and(|s| s.used);
        match request {
            R::EnableHead { id, head } => {
                let name = head_name(rot, &head).unwrap_or_default();
                let obj = init.init(
                    id,
                    ConfigHeadData {
                        name: name.clone(),
                        req: Mutex::new(HeadRequest {
                            enabled: true,
                            ..Default::default()
                        }),
                        config: cfg.clone(),
                    },
                );
                if used {
                    cfg.post_error(
                        zwlr_output_configuration_v1::Error::AlreadyUsed,
                        "configuration already used",
                    );
                    return;
                }
                let _ = obj;
                let mut st = match data.state.lock() {
                    Ok(s) => s,
                    Err(_) => return,
                };
                if st.heads.contains_key(&name) {
                    cfg.post_error(
                        zwlr_output_configuration_v1::Error::AlreadyConfiguredHead,
                        "head configured twice",
                    );
                    return;
                }
                st.heads.insert(
                    name,
                    HeadRequest {
                        enabled: true,
                        ..Default::default()
                    },
                );
            }
            R::DisableHead { .. } if used => {
                cfg.post_error(
                    zwlr_output_configuration_v1::Error::AlreadyUsed,
                    "configuration already used",
                );
            }
            R::DisableHead { head } => {
                let name = head_name(rot, &head).unwrap_or_default();
                if let Ok(mut st) = data.state.lock() {
                    if st.heads.contains_key(&name) {
                        cfg.post_error(
                            zwlr_output_configuration_v1::Error::AlreadyConfiguredHead,
                            "head configured twice",
                        );
                        return;
                    }
                    st.heads.insert(name, HeadRequest::default());
                }
            }
            R::Apply => run_config(rot, cfg, data, true),
            R::Test => run_config(rot, cfg, data, false),
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationHeadV1, ConfigHeadData> for Rot {
    fn request(
        _rot: &mut Rot,
        _client: &Client,
        obj: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        data: &ConfigHeadData,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
        use zwlr_output_configuration_head_v1::{Error as E, Request as R};
        let Ok(mut r) = data.req.lock() else { return };
        let dup = |obj: &ZwlrOutputConfigurationHeadV1| {
            obj.post_error(E::AlreadySet, "property already set");
        };
        match request {
            R::SetMode { mode } => {
                if r.mode.is_some() || r.custom_mode.is_some() {
                    return dup(obj);
                }
                match mode.data::<ModeInfo>() {
                    Some(m) => r.mode = Some(*m),
                    None => obj.post_error(E::InvalidMode, "unknown mode"),
                }
            }
            R::SetCustomMode {
                width,
                height,
                refresh,
            } => {
                if r.mode.is_some() || r.custom_mode.is_some() {
                    return dup(obj);
                }
                if width <= 0 || height <= 0 || refresh < 0 {
                    obj.post_error(E::InvalidCustomMode, "invalid custom mode");
                    return;
                }
                r.custom_mode = Some(ModeInfo {
                    w: width,
                    h: height,
                    mhz: refresh,
                });
            }
            R::SetPosition { x, y } => {
                if r.position.is_some() {
                    return dup(obj);
                }
                r.position = Some((x, y));
            }
            R::SetTransform { transform } => {
                if r.transform.is_some() {
                    return dup(obj);
                }
                match transform {
                    WEnum::Value(t) => match from_wl_transform(t) {
                        Some(t) => r.transform = Some(t),
                        None => obj.post_error(E::InvalidTransform, "invalid transform"),
                    },
                    WEnum::Unknown(_) => obj.post_error(E::InvalidTransform, "invalid transform"),
                }
            }
            R::SetScale { scale } => {
                if r.scale.is_some() {
                    return dup(obj);
                }
                if scale <= 0.0 {
                    obj.post_error(E::InvalidScale, "scale must be positive");
                    return;
                }
                r.scale = Some(scale);
            }
            R::SetAdaptiveSync { state } => {
                if r.adaptive_sync.is_some() {
                    return dup(obj);
                }
                match state {
                    WEnum::Value(zwlr_output_head_v1::AdaptiveSyncState::Enabled) => {
                        r.adaptive_sync = Some(true)
                    }
                    WEnum::Value(zwlr_output_head_v1::AdaptiveSyncState::Disabled) => {
                        r.adaptive_sync = Some(false)
                    }
                    _ => obj.post_error(E::InvalidAdaptiveSyncState, "invalid state"),
                }
            }
            _ => return,
        }
        // Mirror into the configuration's view of this head.
        if let Some(cd) = data.config.data::<ConfigData>()
            && let Ok(mut st) = cd.state.lock()
        {
            st.heads.insert(data.name.clone(), r.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cur() -> OutputSettings {
        OutputSettings {
            enabled: true,
            mode: None,
            scale: 1.0,
            transform: Transform::Normal,
            position: Some((0, 0)),
            vrr: VrrMode::Off,
        }
    }

    fn heads() -> Vec<(String, Vec<ModeInfo>, OutputSettings)> {
        let m = |w, h, mhz| ModeInfo { w, h, mhz };
        vec![
            (
                "DP-1".into(),
                vec![m(2560, 1440, 143_912), m(1920, 1080, 60_000)],
                cur(),
            ),
            ("HDMI-A-1".into(), vec![m(1920, 1080, 60_000)], cur()),
        ]
    }

    fn on() -> HeadRequest {
        HeadRequest {
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn every_head_must_be_configured() {
        let mut req = HashMap::new();
        req.insert("DP-1".to_string(), on());
        assert_eq!(
            validate(&heads(), &req),
            Err(Invalid::Unconfigured("HDMI-A-1".into()))
        );
    }

    #[test]
    fn valid_configuration_yields_settings() {
        let mut req = HashMap::new();
        req.insert(
            "DP-1".to_string(),
            HeadRequest {
                mode: Some(ModeInfo {
                    w: 2560,
                    h: 1440,
                    mhz: 143_912,
                }),
                scale: Some(1.25),
                adaptive_sync: Some(true),
                ..on()
            },
        );
        req.insert(
            "HDMI-A-1".to_string(),
            HeadRequest {
                position: Some((2048, 0)),
                transform: Some(Transform::_90),
                ..on()
            },
        );
        let p = validate(&heads(), &req).unwrap();
        let dp = &p.iter().find(|(n, _)| n == "DP-1").unwrap().1;
        assert_eq!(dp.scale, 1.25);
        assert_eq!(dp.vrr, VrrMode::On);
        let m = dp.mode.unwrap();
        assert_eq!((m.width, m.height), (2560, 1440));
        assert!((m.refresh.unwrap() - 143.912).abs() < 1e-9);
        let hd = &p.iter().find(|(n, _)| n == "HDMI-A-1").unwrap().1;
        assert_eq!(hd.position, Some((2048, 0)));
        assert_eq!(hd.transform, Transform::_90);
    }

    #[test]
    fn heads_can_be_disabled_but_not_all() {
        let mut req = HashMap::new();
        req.insert("DP-1".to_string(), on());
        req.insert("HDMI-A-1".to_string(), HeadRequest::default()); // disable
        let p = validate(&heads(), &req).unwrap();
        assert!(!p.iter().find(|(n, _)| n == "HDMI-A-1").unwrap().1.enabled);
        assert!(p.iter().find(|(n, _)| n == "DP-1").unwrap().1.enabled);
        req.insert("DP-1".to_string(), HeadRequest::default());
        assert!(matches!(validate(&heads(), &req), Err(Invalid::Failed(_))));
    }

    #[test]
    fn unsupported_requests_fail_without_side_effects() {
        let mut req = HashMap::new();
        req.insert("DP-1".to_string(), on());
        req.insert(
            "HDMI-A-1".to_string(),
            HeadRequest {
                custom_mode: Some(ModeInfo {
                    w: 1280,
                    h: 720,
                    mhz: 60_000,
                }),
                ..on()
            },
        );
        assert!(matches!(validate(&heads(), &req), Err(Invalid::Failed(_))));
        req.insert(
            "HDMI-A-1".to_string(),
            HeadRequest {
                scale: Some(9.0),
                ..on()
            },
        );
        assert!(matches!(validate(&heads(), &req), Err(Invalid::Failed(_))));
        // A custom mode equal to an offered one (±1 Hz) is accepted.
        req.insert(
            "HDMI-A-1".to_string(),
            HeadRequest {
                custom_mode: Some(ModeInfo {
                    w: 1920,
                    h: 1080,
                    mhz: 59_940,
                }),
                ..on()
            },
        );
        assert!(validate(&heads(), &req).is_ok());
    }
}
