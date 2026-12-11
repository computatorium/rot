use anyhow::{Context, Result};
use sctk::reexports::client::{Connection, QueueHandle};
use sctk::session_lock::{
    SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
    SessionLockSurfaceConfigure,
};
use smithay_client_toolkit as sctk;

use super::State;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockEvent {
    Locked,
    Finished,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardState {
    pub layout: Option<String>,
    pub caps_lock: bool,
}

impl State {
    pub(super) fn lock_session(&mut self) -> Result<()> {
        if self.session_lock.is_some() {
            return Ok(());
        }
        let manager = SessionLockState::new(&self.globals, &self.qh);
        let lock = manager
            .lock(&self.qh)
            .context("the compositor does not offer ext-session-lock-v1")?;
        self.session_lock = Some(lock);
        Ok(())
    }

    pub(super) fn unlock_session(&mut self) {
        if let Some(lock) = self.session_lock.take() {
            lock.unlock();
        }
    }

    pub(super) fn keyboard_changed(&mut self) {
        let state = KeyboardState {
            layout: self.layouts.get(self.layout_index as usize).cloned(),
            caps_lock: self.mods.caps_lock,
        };
        if state != self.keyboard_state {
            self.keyboard_state = state.clone();
            self.with_app(|app, h| app.keyboard(h, &state));
        }
    }
}

pub(super) fn layout_names(keymap: &str) -> Vec<String> {
    let symbols = keymap
        .find("xkb_symbols")
        .and_then(|at| keymap.get(at..))
        .unwrap_or("");
    let mut named: Vec<(u32, String)> = symbols
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("name[")?;
            let (group, rest) = rest.split_once(']')?;
            let index = group
                .trim()
                .to_ascii_lowercase()
                .strip_prefix("group")?
                .parse::<u32>()
                .ok()?;
            let (_, quoted) = rest.split_once('"')?;
            let (name, _) = quoted.split_once('"')?;
            Some((index, name.to_string()))
        })
        .collect();
    named.sort_by_key(|(i, _)| *i);
    named.dedup_by_key(|(i, _)| *i);
    named.into_iter().map(|(_, n)| n).collect()
}

impl SessionLockHandler for State {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.with_app(|app, h| app.session_lock(h, LockEvent::Locked));
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.session_lock = None;
        self.with_app(|app, h| app.session_lock(h, LockEvent::Finished));
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        surface: SessionLockSurface,
        c: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        let Some(i) = self.win_at(surface.wl_surface()) else {
            return;
        };
        let Some(w) = self.win_mut(i) else { return };
        let (nw, nh) = c.new_size;
        if nw > 0 && nh > 0 {
            w.logical = (nw, nh);
        }
        w.configured = true;
        w.apply_size();
        self.draw_win(i, qh);
    }
}
