mod bluetooth;
mod mixer;
mod network;
mod power;
mod rows;
mod session;
mod sound;

pub use mixer::Mixer;

use rot_desktop::audio::AudioState;
use rot_desktop::nm::{Ap, NetState};
use rot_desktop::power::Profiles;
use rot_desktop::session::{Blocker, Leave};
use rot_sys::secret::Secret;
use rot_ui::{Event, Ui};

use crate::shell::Model;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Session,
    Network,
    Power,
    Sound,
    Bluetooth,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Live<T> {
    #[default]
    Waiting,
    Gone,
    Ready(T),
}

impl<T> Live<T> {
    pub fn of(v: Option<T>) -> Live<T> {
        v.map_or(Live::Gone, Live::Ready)
    }

    pub fn ready(&self) -> Option<&T> {
        match self {
            Live::Ready(v) => Some(v),
            Live::Waiting | Live::Gone => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detail {
    pub net: Live<NetState>,
    pub profiles: Live<Profiles>,
    pub audio: Live<AudioState>,
    pub charge_limit: Option<u8>,
    pub blockers: Option<(Leave, Vec<Blocker>)>,
}

pub struct Cx<'a> {
    pub windows: Option<usize>,
    pub model: &'a Model,
    pub detail: &'a Detail,
    pub problem: Option<String>,
}

pub enum Act {
    Leave(Leave),
    CheckLeave(Leave),
    Settings(&'static str),
    JoinInSettings(String),
    Airplane(bool),
    Wifi(bool),
    WifiConnect { ap: Ap, secret: Option<Secret> },
    WifiDisconnect { device: String },
    Vpn { uuid: String, on: bool },
    Profile(String),
    Brightness(u8),
    Volume { id: u32, percent: f64 },
    Mute { id: u32, on: bool },
    DefaultSink(u32),
    BtPower { adapter: String, on: bool },
    BtLink { device: String, on: bool },
}

enum State {
    Session(session::View),
    Network(network::View),
    Power(power::View),
    Sound(sound::View),
    Bluetooth(bluetooth::View),
}

pub struct View {
    state: State,
    shown: rows::Rendered,
}

impl View {
    pub fn new(pane: Pane) -> View {
        let state = match pane {
            Pane::Session => State::Session(session::View::default()),
            Pane::Network => State::Network(network::View::default()),
            Pane::Power => State::Power(power::View),
            Pane::Sound => State::Sound(sound::View),
            Pane::Bluetooth => State::Bluetooth(bluetooth::View),
        };
        View {
            state,
            shown: rows::Rendered::default(),
        }
    }

    pub fn pane(&self) -> Pane {
        match self.state {
            State::Session(_) => Pane::Session,
            State::Network(_) => Pane::Network,
            State::Power(_) => Pane::Power,
            State::Sound(_) => Pane::Sound,
            State::Bluetooth(_) => Pane::Bluetooth,
        }
    }

    pub fn sync(&mut self, ui: &mut Ui, cx: &Cx<'_>) {
        let rows = match &self.state {
            State::Session(v) => v.rows(cx),
            State::Network(v) => v.rows(cx),
            State::Power(v) => v.rows(cx),
            State::Sound(v) => v.rows(cx),
            State::Bluetooth(v) => v.rows(cx),
        };
        self.shown.show(ui, rows);
    }

    pub fn event(&mut self, ui: &Ui, cx: &Cx<'_>, e: &Event) -> Option<Act> {
        let (key, input) = self.shown.input(ui, e)?;
        match &mut self.state {
            State::Session(v) => v.input(key, input),
            State::Network(v) => v.input(cx, key, input, || self.shown.secret(ui)),
            State::Power(v) => v.input(cx, key, input),
            State::Sound(v) => v.input(cx, key, input),
            State::Bluetooth(v) => v.input(cx, key, input),
        }
    }
}
