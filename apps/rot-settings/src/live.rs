//! What the live pages (Displays, Sound, Network, Power, Bluetooth, Default
//! applications) send around: [`Update`]s from backend threads to the UI
//! thread and [`Op`]s from controls to whoever acts on them. Both are plain
//! data, so pages and tests never touch a bus, a socket or a process.

use crate::backends::audio::AudioState;
use crate::backends::bluez::{AgentEvent, BtState};
use crate::backends::login::{Flag, LoginState};
use crate::backends::mime::MimeState;
use crate::backends::nm::{NetState, Security};
use crate::backends::outputs::Head;
use crate::backends::power::{Battery, Profiles};
use crate::backends::users::UsersState;

/// What a live control does.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    // Sound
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
    // Network
    Airplane {
        on: bool,
    },
    WifiScan,
    WifiConnect {
        device: String,
        ap: String,
        ssid: String,
        security: Security,
    },
    WifiDisconnect {
        device: String,
    },
    WifiForget {
        ssid: String,
    },
    // Power
    Profile(String),
    // Bluetooth (object paths of the adapter and the device)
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
    // Default applications
    MimeDefault {
        role: usize,
        id: String,
    },
    // Users: the Ask ops only open a dialog; the others go to
    // AccountsService (`UserPassword` opens a terminal running `passwd`)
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
    // Login (greetd/tuigreet in /etc/greetd/config.toml)
    LoginSession {
        command: String,
    },
    LoginFlag {
        flag: Flag,
        on: bool,
    },
    // Displays (edits of the draft; the compositor is only touched by
    // Apply)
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
    OutTransform {
        head: String,
        index: usize,
    },
    OutApply,
    OutReset,
    OutSave,
}

impl Op {
    /// The op a slider or spin box sends for `v`.
    pub fn with_level(&self, v: f64) -> Op {
        match self.clone() {
            Op::AudioVolume { id, .. } => Op::AudioVolume { id, percent: v },
            Op::OutScale { head, .. } => Op::OutScale { head, value: v },
            Op::OutX { head, .. } => Op::OutX { head, value: v },
            Op::OutY { head, .. } => Op::OutY { head, value: v },
            other => other,
        }
    }

    /// The op a switch sends for `on`.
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
            other => other,
        }
    }

    /// Runs on the D-Bus worker (NetworkManager, power-profiles-daemon,
    /// BlueZ).
    pub fn is_bus(&self) -> bool {
        matches!(
            self,
            Op::Airplane { .. }
                | Op::WifiScan
                | Op::WifiConnect { .. }
                | Op::WifiDisconnect { .. }
                | Op::WifiForget { .. }
                | Op::Profile(_)
        ) || self.is_bluetooth()
            || self.is_accounts()
    }

    /// AccountsService calls.
    pub fn is_accounts(&self) -> bool {
        matches!(
            self,
            Op::UserFullName { .. }
                | Op::UserAdd { .. }
                | Op::UserRemove { .. }
                | Op::UserAdmin { .. }
        )
    }

    pub fn is_login(&self) -> bool {
        matches!(self, Op::LoginSession { .. } | Op::LoginFlag { .. })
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

    /// Edits of the Displays draft change no widgets that need rebuilding
    /// while the user is typing in them.
    pub fn is_draft_edit(&self) -> bool {
        matches!(
            self,
            Op::OutScale { .. } | Op::OutX { .. } | Op::OutY { .. }
        )
    }
}

/// A backend's last word.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Feed<T> {
    #[default]
    Loading,
    /// Not available: the reason, one line.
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

/// From backend threads to the UI thread.
pub enum Update {
    Audio(Result<AudioState, String>),
    Net(Result<NetState, String>),
    Profiles(Result<Profiles, String>),
    /// `None`: no battery.
    Battery(Option<Battery>),
    Mime(Result<MimeState, String>),
    Bt(Result<BtState, String>),
    Users(Result<UsersState, String>),
    /// Whether AccountsService is installed (running or activatable).
    Accounts(bool),
    Login(Result<LoginState, String>),
    /// The Bluetooth pairing agent has something for the user.
    BtAgent(AgentEvent),
    Outputs(Result<Vec<Head>, String>),
    OutputsApplied {
        token: u64,
        result: Result<(), String>,
    },
    /// An action finished; the page's own feed shows the new state.
    Done {
        op: Op,
        result: Result<(), String>,
    },
}
