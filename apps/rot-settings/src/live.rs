use crate::backends::alerts::AlertState;
use crate::backends::bluez::AgentEvent;
use crate::backends::outputs::Head;
use rot_core::greeter::{Flag, Kind};
use rot_core::login::LoginState;
use rot_desktop::audio::AudioState;
use rot_desktop::bluez::BtState;
use rot_desktop::defaults::MimeState;
use rot_desktop::nm::{NetState, Security};
use rot_desktop::nm_conn::Props;
use rot_desktop::nm_eap::Eap;
use rot_desktop::nm_vpn::Spec;
use rot_desktop::power::Profiles;
use rot_desktop::printers::{Found, Overview};
use rot_desktop::region::Region;
use rot_desktop::upower::Battery;
use rot_desktop::users::UsersState;
use rot_sys::secret::Secret;

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    AudioDefault {
        id: u32,
    },
    AudioVolume {
        id: u32,
        percent: f64,
    },
    AudioMute {
        id: u32,
        on: bool,
    },

    Airplane {
        on: bool,
    },
    WifiScan,
    WifiConnect {
        device: String,
        ap: String,
        ssid: String,
        security: Security,
        hidden: bool,
        all_users: bool,
    },
    WifiEnterprise {
        device: String,
        ap: String,
        ssid: String,
        hidden: bool,
        all_users: bool,
        eap: Box<Eap>,
    },
    WiredEnterprise {
        device: String,
        name: String,
        all_users: bool,
        eap: Box<Eap>,
    },
    AskWiredEap {
        device: String,
        name: String,
    },
    AskHiddenWifi {
        device: String,
    },
    AskConnection {
        uuid: String,
    },
    ConnectionApply {
        uuid: String,
        props: Box<Props>,
    },
    AskHotspot {
        device: String,
    },
    Hotspot {
        device: String,
        ssid: String,
        password: Secret,
    },
    WifiDisconnect {
        device: String,
    },
    WifiForget {
        ssid: String,
    },

    Profile(String),

    BtPower {
        adapter: String,
        on: bool,
    },
    BtDiscoverable {
        adapter: String,
        on: bool,
    },
    BtScan {
        adapter: String,
        on: bool,
    },
    BtPair {
        device: String,
    },
    BtConnect {
        device: String,
    },
    BtDisconnect {
        device: String,
    },
    BtTrust {
        device: String,
        on: bool,
    },
    BtRemove {
        adapter: String,
        device: String,
    },

    MimeDefault {
        role: usize,
        id: String,
    },

    AskFullName {
        user: String,
    },
    AskAddUser,
    AskRemoveUser {
        user: String,
        uid: u32,
    },
    UserFullName {
        user: String,
        full: String,
    },
    UserAdd {
        user: String,
        full: String,
    },
    UserRemove {
        user: String,
        uid: u32,
    },
    UserAdmin {
        user: String,
        on: bool,
    },
    UserPassword,

    LoginSession {
        command: String,
    },
    LoginFlag {
        flag: Flag,
        on: bool,
    },
    LoginKind {
        kind: Kind,
    },

    OutEnabled {
        head: String,
        on: bool,
    },
    OutMode {
        head: String,
        index: usize,
    },
    OutScalePreset {
        head: String,
        index: usize,
    },
    OutScale {
        head: String,
        value: f64,
    },
    OutX {
        head: String,
        value: f64,
    },
    OutY {
        head: String,
        value: f64,
    },
    OutPlace {
        head: String,
        x: i32,
        y: i32,
    },
    OutTransform {
        head: String,
        index: usize,
    },
    OutApply,
    OutReset,
    OutSave,

    VpnConnect {
        uuid: String,
    },
    VpnDisconnect {
        uuid: String,
    },
    VpnRemove {
        uuid: String,
    },
    AskVpnImport,
    AskVpnAdd,
    VpnAdd {
        spec: Box<Spec>,
    },
    VpnImport {
        path: String,
    },

    RegionLanguage {
        value: String,
    },
    RegionLayout {
        value: String,
    },
    RegionFormat {
        key: String,
        value: String,
    },

    PrinterScan,
    PrinterAdd {
        label: String,
        uri: String,
    },
    PrinterDefault {
        name: String,
    },
    PrinterTest {
        name: String,
    },
    PrinterRemove {
        name: String,
    },
    JobCancel {
        id: String,
    },

    ClearRecent,
    CleanNow,

    ChargeLimit {
        percent: u8,
    },
    FingerprintEnroll,
    FingerprintRemove,
    FingerprintLock {
        on: bool,
    },

    NotifyDnd {
        on: bool,
    },
    NotifyMute {
        app: String,
        on: bool,
    },
}

impl Op {
    pub fn with_level(&self, v: f64) -> Op {
        match self.clone() {
            Op::AudioVolume { id, .. } => Op::AudioVolume { id, percent: v },
            Op::OutScale { head, .. } => Op::OutScale { head, value: v },
            Op::OutX { head, .. } => Op::OutX { head, value: v },
            Op::OutY { head, .. } => Op::OutY { head, value: v },
            other => other,
        }
    }

    pub fn with_on(&self, on: bool) -> Op {
        match self.clone() {
            Op::AudioMute { id, .. } => Op::AudioMute { id, on },
            Op::Airplane { .. } => Op::Airplane { on },
            Op::BtPower { adapter, .. } => Op::BtPower { adapter, on },
            Op::BtDiscoverable { adapter, .. } => Op::BtDiscoverable { adapter, on },
            Op::BtTrust { device, .. } => Op::BtTrust { device, on },
            Op::OutEnabled { head, .. } => Op::OutEnabled { head, on },
            Op::UserAdmin { user, .. } => Op::UserAdmin { user, on },
            Op::LoginFlag { flag, .. } => Op::LoginFlag { flag, on },
            Op::NotifyDnd { .. } => Op::NotifyDnd { on },
            Op::NotifyMute { app, .. } => Op::NotifyMute { app, on },
            other => other,
        }
    }

    pub fn is_bus(&self) -> bool {
        matches!(
            self,
            Op::Airplane { .. }
                | Op::WifiScan
                | Op::WifiConnect { .. }
                | Op::WifiEnterprise { .. }
                | Op::WiredEnterprise { .. }
                | Op::WifiDisconnect { .. }
                | Op::WifiForget { .. }
                | Op::VpnConnect { .. }
                | Op::VpnDisconnect { .. }
                | Op::VpnRemove { .. }
                | Op::VpnAdd { .. }
                | Op::ConnectionApply { .. }
                | Op::Hotspot { .. }
                | Op::Profile(_)
        ) || self.is_bluetooth()
            || self.is_accounts()
    }

    pub fn is_accounts(&self) -> bool {
        matches!(
            self,
            Op::UserFullName { .. }
                | Op::UserAdd { .. }
                | Op::UserRemove { .. }
                | Op::UserAdmin { .. }
        )
    }

    pub fn is_region(&self) -> bool {
        matches!(
            self,
            Op::RegionLanguage { .. } | Op::RegionLayout { .. } | Op::RegionFormat { .. }
        )
    }

    pub fn is_printer(&self) -> bool {
        matches!(
            self,
            Op::PrinterAdd { .. }
                | Op::PrinterDefault { .. }
                | Op::PrinterTest { .. }
                | Op::PrinterRemove { .. }
                | Op::JobCancel { .. }
        )
    }

    pub fn is_login(&self) -> bool {
        matches!(
            self,
            Op::LoginSession { .. } | Op::LoginFlag { .. } | Op::LoginKind { .. }
        )
    }

    pub fn is_bluetooth(&self) -> bool {
        matches!(
            self,
            Op::BtPower { .. }
                | Op::BtDiscoverable { .. }
                | Op::BtScan { .. }
                | Op::BtPair { .. }
                | Op::BtConnect { .. }
                | Op::BtDisconnect { .. }
                | Op::BtTrust { .. }
                | Op::BtRemove { .. }
        )
    }

    pub fn is_draft_edit(&self) -> bool {
        matches!(
            self,
            Op::OutScale { .. } | Op::OutX { .. } | Op::OutY { .. }
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Feed<T> {
    #[default]
    Loading,

    Down(String),
    Up(T),
}

impl<T> Feed<T> {
    pub fn from_result(r: Result<T, String>) -> Feed<T> {
        match r {
            Ok(v) => Feed::Up(v),
            Err(e) => Feed::Down(e),
        }
    }
}

pub enum Update {
    Audio(Result<AudioState, String>),
    Net(Result<NetState, String>),
    Profiles(Result<Profiles, String>),

    Battery(Option<Battery>),
    Mime(Result<MimeState, String>),
    Bt(Result<BtState, String>),
    Users(Result<UsersState, String>),

    Accounts(bool),
    Login(Result<LoginState, String>),
    Preview {
        path: String,
        image: Result<rot_ui::Image, String>,
    },

    Region(Result<Region, String>),
    Printers(Result<Overview, String>),
    Found(Result<Vec<Found>, String>),
    Alerts(Result<AlertState, String>),

    BtAgent(AgentEvent),
    Outputs(Result<Vec<Head>, String>),
    OutputsApplied {
        token: u64,
        result: Result<(), String>,
    },

    Done {
        op: Op,
        result: Result<(), String>,
    },
}
