use rot_core::chord::{Chord, ChordKey};
use rot_core::shortcuts::{MAX_ID, MAX_PER_APP, valid_id};
use serde::Deserialize;
use serde_json::{Value, json};
use xkbcommon::xkb::Keysym;

use crate::action::{KeyCombo, Mods, describe};
use crate::config::Binding;

const MAX_PER_CLIENT: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    pub id: String,
    pub keys: String,
}

struct Grab {
    client: u64,
    app: String,
    id: String,
    combo: KeyCombo,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub client: u64,
    pub app: String,
    pub id: String,
}

#[derive(Default)]
pub struct Grabs {
    list: Vec<Grab>,
    held: Vec<(u32, Hit)>,
}

fn bare_text(c: &Chord) -> bool {
    !(c.ctrl || c.alt || c.logo) && matches!(c.key, ChordKey::Char(_) | ChordKey::Space)
}

impl Grabs {
    pub fn set(
        &mut self,
        client: u64,
        app: String,
        wanted: Vec<Wanted>,
        bindings: &[Binding],
    ) -> Result<Value, String> {
        if app.len() > MAX_ID || app.chars().any(char::is_control) {
            return Err("grab: the app id is too long or has control characters".into());
        }
        if wanted.len() > MAX_PER_APP {
            return Err(format!("grab: at most {MAX_PER_APP} shortcuts per app"));
        }
        let others = self
            .list
            .iter()
            .filter(|g| g.client == client && g.app != app)
            .count();
        if others + wanted.len() > MAX_PER_CLIENT {
            return Err(format!(
                "grab: at most {MAX_PER_CLIENT} shortcuts per client"
            ));
        }
        self.list.retain(|g| !(g.client == client && g.app == app));
        self.held
            .retain(|(_, h)| !(h.client == client && h.app == app));
        let mut out = Vec::new();
        for w in wanted {
            let refused =
                |why: String| json!({"id": w.id, "keys": w.keys, "bound": false, "reason": why});
            if !valid_id(&w.id) {
                out.push(refused(
                    "the shortcut id is empty, too long or has control characters".into(),
                ));
                continue;
            }
            let chord = match Chord::parse(&w.keys) {
                Ok(c) => c,
                Err(e) => {
                    out.push(refused(e));
                    continue;
                }
            };
            if bare_text(&chord) {
                out.push(refused(
                    "a key that types text needs Ctrl, Alt or Super".into(),
                ));
                continue;
            }
            let Some(combo) = KeyCombo::from_chord(&chord) else {
                out.push(refused("this key is not on the keyboard layout".into()));
                continue;
            };
            if let Some(b) = bindings.iter().find(|b| b.combo == combo) {
                out.push(refused(format!("used by Rot: {}", describe(&b.text))));
                continue;
            }
            if let Some(g) = self.list.iter().find(|g| g.combo == combo) {
                out.push(refused(format!("used by {}", g.app)));
                continue;
            }
            out.push(json!({"id": w.id, "keys": combo.shown(), "bound": true}));
            self.list.push(Grab {
                client,
                app: app.clone(),
                id: w.id,
                combo,
            });
        }
        Ok(Value::Array(out))
    }

    pub fn ungrab(&mut self, app: &str) {
        self.list.retain(|g| g.app != app);
        self.held.retain(|(_, h)| h.app != app);
    }

    pub fn drop_client(&mut self, client: u64) {
        self.list.retain(|g| g.client != client);
        self.held.retain(|(_, h)| h.client != client);
    }

    pub fn press(&mut self, code: u32, mods: Mods, sym: Keysym) -> Option<Hit> {
        let g = self
            .list
            .iter()
            .find(|g| g.combo.mods == mods && g.combo.sym == sym)?;
        let hit = Hit {
            client: g.client,
            app: g.app.clone(),
            id: g.id.clone(),
        };
        self.held.retain(|(c, _)| *c != code);
        self.held.push((code, hit.clone()));
        Some(hit)
    }

    pub fn release(&mut self, code: u32) -> Option<Hit> {
        let at = self.held.iter().position(|(c, _)| *c == code)?;
        Some(self.held.swap_remove(at).1)
    }
}
