//! Input methods through text-input-v3.

use sctk::dispatch2::Dispatch2;
use sctk::reexports::client::{Connection, Proxy, QueueHandle};
use sctk::reexports::protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3,
    zwp_text_input_v3::{self, ZwpTextInputV3},
};
use smithay_client_toolkit as sctk;

use crate::widget::Input;

use super::State;
use super::protocols::Proto;

#[derive(Default)]
pub(super) struct ImePending {
    pub(super) preedit: Option<(String, i32, i32)>,
    pub(super) commit: Option<String>,
    pub(super) delete: Option<(u32, u32)>,
}

impl State {
    /// Keep text-input-v3 in step with the focused widget of the window
    /// that has the keyboard.
    pub(super) fn update_ime(&mut self) {
        let Some(ti) = &self.text_input else { return };
        if !self.ti_entered {
            return;
        }
        let st = self
            .key_target()
            .and_then(|t| self.wins.get(t))
            .and_then(|w| w.ui.ime());
        match st {
            Some(s) => {
                let r = s.caret_rect;
                let rect = [r.x as i32, r.y as i32, r.w.max(1.0) as i32, r.h as i32];
                let new = (s.text, s.caret, s.anchor, rect);
                if !self.ti_enabled {
                    ti.enable();
                    self.ti_enabled = true;
                    self.ti_state = None;
                }
                if self.ti_state.as_ref() != Some(&new) {
                    // The protocol limits surrounding text to 4000 bytes.
                    if new.0.len() < 4000 {
                        ti.set_surrounding_text(new.0.clone(), new.1 as i32, new.2 as i32);
                    }
                    ti.set_cursor_rectangle(rect[0], rect[1], rect[2], rect[3]);
                    ti.commit();
                    self.ti_state = Some(new);
                }
            }
            None if self.ti_enabled => {
                ti.disable();
                ti.commit();
                self.ti_enabled = false;
                self.ti_state = None;
            }
            None => {}
        }
    }
}

impl Dispatch2<ZwpTextInputManagerV3, State> for Proto {
    fn event(
        &self,
        _: &mut State,
        _: &ZwpTextInputManagerV3,
        _: <ZwpTextInputManagerV3 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<ZwpTextInputV3, State> for Proto {
    fn event(
        &self,
        st: &mut State,
        _: &ZwpTextInputV3,
        e: zwp_text_input_v3::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        use zwp_text_input_v3::Event as E;
        match e {
            E::Enter { .. } => {
                st.ti_entered = true;
                st.ti_enabled = false;
                st.ti_state = None;
            }
            E::Leave { .. } => {
                st.ti_entered = false;
                if let Some(ti) = &st.text_input {
                    ti.disable();
                    ti.commit();
                }
                st.ti_enabled = false;
            }
            E::PreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => {
                st.ime.preedit = Some((text.unwrap_or_default(), cursor_begin, cursor_end));
            }
            E::CommitString { text } => st.ime.commit = text,
            E::DeleteSurroundingText {
                before_length,
                after_length,
            } => {
                st.ime.delete = Some((before_length, after_length));
            }
            E::Done { .. } => {
                // Order per protocol: delete, commit, then preedit.
                let p = std::mem::take(&mut st.ime);
                let Some(wi) = st.key_target() else { return };
                let Some(w) = st.win_mut(wi) else { return };
                if let Some((b, a)) = p.delete {
                    w.ui.ime_input(Input::DeleteSurrounding {
                        before: b as usize,
                        after: a as usize,
                    });
                }
                if let Some(t) = p.commit {
                    w.ui.ime_input(Input::Commit(t));
                }
                let (text, b, e) = p.preedit.unwrap_or_default();
                let cursor = (b >= 0 && e >= 0).then_some((b as usize, e as usize));
                w.ui.ime_input(Input::Preedit { text, cursor });
            }
            _ => {}
        }
    }
}
