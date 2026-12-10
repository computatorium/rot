use rot_theme::Tokens;

#[derive(Debug, PartialEq)]
pub enum Reload {
    Changed(Box<Tokens>),

    Unchanged,

    Invalid(String),
}

pub struct ThemeWatch {
    last: Tokens,
    last_error: Option<String>,
}

impl ThemeWatch {
    pub fn new(current: &Tokens) -> ThemeWatch {
        ThemeWatch {
            last: current.clone(),
            last_error: None,
        }
    }

    pub fn apply(&mut self, loaded: anyhow::Result<Tokens>) -> Reload {
        match loaded {
            Ok(t) => {
                self.last_error = None;
                if t == self.last {
                    Reload::Unchanged
                } else {
                    self.last = t.clone();
                    Reload::Changed(Box::new(t))
                }
            }
            Err(e) => {
                let msg = format!("{e:#}").replace('\n', " ");
                if self.last_error.as_deref() == Some(&msg) {
                    Reload::Unchanged
                } else {
                    self.last_error = Some(msg.clone());
                    Reload::Invalid(format!(
                        "rot-ui: appearance: {msg}; keeping the last good theme"
                    ))
                }
            }
        }
    }
}
