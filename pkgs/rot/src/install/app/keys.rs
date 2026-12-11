use std::collections::VecDeque;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{Act, App, Busy, Confirm, ConfirmAction, Overlay};
use crate::install::exec::{Job, Step};
use crate::install::probe::RunMode;
use crate::install::ui::theme::Tone;

impl App {
    pub(super) fn overlay_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(ov) = self.overlay.take() else {
            return;
        };
        match ov {
            Overlay::Help | Overlay::Message(_) => {
                if !matches!(
                    key.code,
                    KeyCode::Esc
                        | KeyCode::Enter
                        | KeyCode::Char('q')
                        | KeyCode::Char(' ')
                        | KeyCode::F(1)
                        | KeyCode::Char('?')
                ) {
                    self.overlay = Some(ov);
                }
            }
            Overlay::Picker(mut p) => {
                let matches = p.matches();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter => {
                        let value = match matches.get(p.sel) {
                            Some(&i) => p.entries[i].value.clone(),
                            None if p.free && !p.filter.is_empty() => {
                                p.filter.trimmed().to_string()
                            }
                            None => {
                                self.overlay = Some(Overlay::Picker(p));
                                return;
                            }
                        };
                        let kind = p.kind;
                        if let Err(e) = self.apply_pick(kind, value) {
                            p.note = e;
                            self.overlay = Some(Overlay::Picker(p));
                        }
                        return;
                    }
                    KeyCode::Up => p.sel = p.sel.saturating_sub(1),
                    KeyCode::Down => {
                        if p.sel + 1 < matches.len() {
                            p.sel += 1;
                        }
                    }
                    KeyCode::PageUp => p.sel = p.sel.saturating_sub(10),
                    KeyCode::PageDown => p.sel = (p.sel + 10).min(matches.len().saturating_sub(1)),
                    KeyCode::Tab if p.free && !p.filter.is_empty() => {
                        let v = p.filter.trimmed().to_string();
                        let kind = p.kind;
                        if let Err(e) = self.apply_pick(kind, v) {
                            p.note = e;
                            self.overlay = Some(Overlay::Picker(p));
                        }
                        return;
                    }
                    _ => {
                        if p.filter.handle(&key) {
                            p.sel = 0;
                            p.scroll = 0;
                        }
                    }
                }
                self.overlay = Some(Overlay::Picker(p));
            }
            Overlay::Confirm(mut c) => {
                let typed_ok = c
                    .typed
                    .as_ref()
                    .is_none_or(|(want, got)| got.as_str() == want.as_str());
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Char('n') if c.typed.is_none() && !ctrl => return,
                    KeyCode::Enter if typed_ok => {
                        self.confirmed(c.action);
                        return;
                    }
                    KeyCode::Char('y') if c.typed.is_none() && !ctrl => {
                        self.confirmed(c.action);
                        return;
                    }
                    _ => {
                        if let Some((_, t)) = &mut c.typed {
                            t.handle(&key);
                        }
                    }
                }
                self.overlay = Some(Overlay::Confirm(c));
            }
        }
    }

    pub(super) fn confirmed(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::Quit => {
                if self.install.running || self.busy.is_some() {
                    self.worker.cancel.cancel();
                    self.install.cancel_requested = true;
                    self.quit_after_worker = true;
                    self.status = Some((
                        "Stopping at the next safe point, then quitting...".into(),
                        Tone::Warn,
                    ));
                } else {
                    self.quit = true;
                }
            }
            ConfirmAction::Install => self.start_install(false),
            ConfirmAction::CancelInstall => {
                self.install.cancel_requested = true;
                self.worker.cancel.cancel();
            }
            ConfirmAction::Reboot => {
                self.busy = Some(Busy {
                    title: "Restarting".into(),
                    lines: VecDeque::new(),
                    cancellable: false,
                });
                self.worker.submit(Job::Reboot);
            }
            ConfirmAction::LeaveFailed => {
                self.busy = Some(Busy {
                    title: "Unmounting the target".into(),
                    lines: VecDeque::new(),
                    cancellable: false,
                });
                self.worker.submit(Job::Release);
            }
        }
    }

    pub fn failure_buttons(&self) -> Vec<(String, Act)> {
        let Some(f) = &self.install.failure else {
            return Vec::new();
        };
        let mut v = Vec::new();
        if self.run_mode == RunMode::FirstBoot {
            if f.step == Step::Deploy {
                v.push((
                    "Keep the current system for now".to_string(),
                    Act::ApplyLater,
                ));
            }
            v.push(("Try again".to_string(), Act::RetryDeploy));
            v.push(("Open a shell".to_string(), Act::Shell));
            return v;
        }
        if f.step.deploy_phase() || (matches!(f.step, Step::Mount | Step::Encrypt) && f.formatted) {
            v.push(("Retry deploy (no formatting)".to_string(), Act::RetryDeploy));
        }
        v.push(("Open a shell".to_string(), Act::Shell));
        v.push(("Back".to_string(), Act::LeaveFailed));
        v
    }

    pub(super) fn install_key(&mut self, key: KeyEvent) {
        let page = self.install.log_height.saturating_sub(2).max(1);
        let max_back = self.install.wrapped.saturating_sub(self.install.log_height);
        match key.code {
            KeyCode::Up => self.install.back = (self.install.back + 1).min(max_back),
            KeyCode::Down => self.install.back = self.install.back.saturating_sub(1),
            KeyCode::PageUp => self.install.back = (self.install.back + page).min(max_back),
            KeyCode::PageDown => self.install.back = self.install.back.saturating_sub(page),
            KeyCode::Home => self.install.back = max_back,
            KeyCode::End => self.install.back = 0,
            _ => {}
        }
        if self.install.running {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('c'))
                && !self.install.cancel_requested
            {
                self.overlay = Some(Overlay::Confirm(Confirm {
                    title: "Stop the installation?".into(),
                    body: vec![
                        ("The installation stops at the next safe point. Partitioning and formatting commands that already started are allowed to finish; a running system build is stopped.".into(), Tone::Normal),
                        ("The target disk is left partly installed. You can retry the deployment without formatting afterwards.".into(), Tone::Warn),
                    ],
                    typed: None,
                    yes: "Stop".into(),
                    no: "Continue".into(),
                    action: ConfirmAction::CancelInstall,
                }));
            }
            return;
        }
        let buttons = self.failure_buttons();
        if buttons.is_empty() {
            return;
        }
        let n = buttons.len();
        match key.code {
            KeyCode::Tab | KeyCode::Right => self.install.button = (self.install.button + 1) % n,
            KeyCode::BackTab | KeyCode::Left => {
                self.install.button = (self.install.button + n - 1) % n
            }
            KeyCode::Enter => {
                let a = buttons[self.install.button.min(n - 1)].1.clone();
                self.activate(a, false);
            }
            KeyCode::Char('q') => self.ask_quit(),
            _ => {}
        }
    }
}
