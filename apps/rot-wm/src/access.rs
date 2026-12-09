use std::time::Duration;

use smithay::backend::input::{InputTime, KeyState};
use smithay::input::keyboard::{KeyboardSource, Keycode};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};

use crate::state::Rot;

const EVDEV_OFFSET: u32 = 8;
const MODIFIERS: [u32; 8] = [42, 54, 29, 97, 56, 100, 125, 126];
const REMEMBER: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Held { used: bool },
    Latched,
    Locked,
}

#[derive(Clone, Copy)]
struct Sticky {
    code: u32,
    phase: Phase,
    swallow_release: bool,
}

pub struct Access {
    mods: [Sticky; 8],
    released: Vec<(u32, u32)>,
    ignored: Vec<u32>,
    pending: Vec<u32>,
}

impl Default for Access {
    fn default() -> Self {
        Access {
            mods: MODIFIERS.map(|evdev| Sticky {
                code: evdev + EVDEV_OFFSET,
                phase: Phase::Idle,
                swallow_release: false,
            }),
            released: Vec::new(),
            ignored: Vec::new(),
            pending: Vec::new(),
        }
    }
}

fn take(list: &mut Vec<u32>, code: u32) -> bool {
    let before = list.len();
    list.retain(|c| *c != code);
    before != list.len()
}

impl Access {
    fn bounced(&self, code: u32, time: u32, window: u32) -> bool {
        self.released
            .iter()
            .any(|(c, t)| *c == code && time.wrapping_sub(*t) < window)
    }

    fn note_release(&mut self, code: u32, time: u32) {
        self.released.retain(|(c, _)| *c != code);
        self.released.push((code, time));
        let extra = self.released.len().saturating_sub(REMEMBER);
        self.released.drain(..extra);
    }

    fn sticky(&mut self, code: u32) -> Option<&mut Sticky> {
        self.mods.iter_mut().find(|m| m.code == code)
    }
}

impl Rot {
    pub fn access_key(&mut self, code: Keycode, state: KeyState, time: u32) {
        let a = &self.c.config.raw.accessibility;
        let (bounce, slow, sticky) = (a.bounce_keys_ms, a.slow_keys_ms, a.sticky_keys);
        let raw = code.raw();
        if bounce == 0 && slow == 0 && !sticky {
            self.key_core(
                code,
                state,
                InputTime::from_millis(time),
                KeyboardSource::MAIN,
                false,
            );
            return;
        }
        match state {
            KeyState::Pressed => {
                if bounce > 0 && self.c.access.bounced(raw, time, bounce) {
                    self.c.access.ignored.push(raw);
                    return;
                }
                if slow > 0 {
                    self.c.access.pending.push(raw);
                    let ready = time.wrapping_add(slow);
                    let _ = self.c.handle.insert_source(
                        Timer::from_duration(Duration::from_millis(u64::from(slow))),
                        move |_, _, rot| {
                            rot.slow_ready(raw, ready);
                            TimeoutAction::Drop
                        },
                    );
                    return;
                }
                self.sticky_key(raw, state, time);
            }
            KeyState::Released => {
                if take(&mut self.c.access.ignored, raw) || take(&mut self.c.access.pending, raw) {
                    return;
                }
                self.c.access.note_release(raw, time);
                self.sticky_key(raw, state, time);
            }
        }
    }

    fn slow_ready(&mut self, raw: u32, time: u32) {
        if take(&mut self.c.access.pending, raw) {
            self.sticky_key(raw, KeyState::Pressed, time);
        }
    }

    fn deliver(&mut self, raw: u32, state: KeyState, time: u32) {
        self.key_core(
            Keycode::new(raw),
            state,
            InputTime::from_millis(time),
            KeyboardSource::MAIN,
            false,
        );
    }

    fn sticky_key(&mut self, raw: u32, state: KeyState, time: u32) {
        if !self.c.config.raw.accessibility.sticky_keys {
            self.deliver(raw, state, time);
            return;
        }
        let Some(m) = self.c.access.sticky(raw).copied() else {
            self.sticky_plain(raw, state, time);
            return;
        };
        let mut next = m;
        match (state, m.phase) {
            (KeyState::Pressed, Phase::Latched) => {
                next.phase = Phase::Locked;
                next.swallow_release = true;
            }
            (KeyState::Pressed, Phase::Locked) => {
                next.phase = Phase::Idle;
                next.swallow_release = true;
                self.deliver(raw, KeyState::Released, time);
            }
            (KeyState::Pressed, _) => {
                next.phase = Phase::Held { used: false };
                self.deliver(raw, state, time);
            }
            (KeyState::Released, _) if m.swallow_release => next.swallow_release = false,
            (KeyState::Released, Phase::Held { used: false }) => next.phase = Phase::Latched,
            (KeyState::Released, Phase::Held { used: true } | Phase::Idle) => {
                next.phase = Phase::Idle;
                self.deliver(raw, state, time);
            }
            (KeyState::Released, Phase::Latched | Phase::Locked) => {}
        }
        if let Some(slot) = self.c.access.sticky(raw) {
            *slot = next;
        }
    }

    fn sticky_plain(&mut self, raw: u32, state: KeyState, time: u32) {
        if state == KeyState::Released {
            self.deliver(raw, state, time);
            return;
        }
        for m in &mut self.c.access.mods {
            if let Phase::Held { used } = &mut m.phase {
                *used = true;
            }
        }
        self.deliver(raw, state, time);
        self.release_latched(time);
    }

    fn release_latched(&mut self, time: u32) {
        let latched: Vec<u32> = self
            .c
            .access
            .mods
            .iter_mut()
            .filter(|m| m.phase == Phase::Latched)
            .map(|m| {
                m.phase = Phase::Idle;
                m.code
            })
            .collect();
        for code in latched {
            self.deliver(code, KeyState::Released, time);
        }
    }

    pub fn access_reload(&mut self) {
        if self.c.config.raw.accessibility.sticky_keys {
            return;
        }
        let held: Vec<u32> = self
            .c
            .access
            .mods
            .iter_mut()
            .filter(|m| matches!(m.phase, Phase::Latched | Phase::Locked))
            .map(|m| {
                m.phase = Phase::Idle;
                m.code
            })
            .collect();
        for code in held {
            self.deliver(code, KeyState::Released, 0);
        }
    }
}
