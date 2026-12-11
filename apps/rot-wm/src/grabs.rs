use std::collections::HashMap;
use std::rc::Rc;
use std::str::FromStr;

use rot_core::shortcuts::{MAX_GRANTS, MAX_ID, MAX_PER_APP, valid_id};
use rot_desktop::wm::{Grabbed, Refusal, Wanted};
use xkbcommon::xkb::{self, Keysym};

use crate::action::{KeyCombo, Mods};
use crate::config::Binding;

struct Grab {
    client: u64,
    app: Rc<str>,
    id: Rc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub client: u64,
    pub app: Rc<str>,
    pub id: Rc<str>,
}

#[derive(Default)]
pub struct Grabs {
    keys: HashMap<KeyCombo, Grab>,
    held: Vec<(u32, Hit)>,
}

fn needs_modifier(c: &KeyCombo) -> bool {
    if c.mods.ctrl || c.mods.alt || c.mods.logo {
        return false;
    }
    let raw = c.sym.raw();
    let function = (Keysym::F1.raw()..=Keysym::F35.raw()).contains(&raw);
    let media = xkb::keysym_get_name(c.sym).starts_with("XF86");
    !(function || media)
}

impl Grabs {
    pub fn set(
        &mut self,
        client: u64,
        app: &str,
        wanted: Vec<Wanted>,
        bindings: &[Binding],
    ) -> Result<Vec<Grabbed>, String> {
        if app.is_empty() || app.len() > MAX_ID || app.chars().any(char::is_control) {
            return Err("grab: the app id is empty, too long or has control characters".into());
        }
        if wanted.len() > MAX_PER_APP {
            return Err(format!("grab: at most {MAX_PER_APP} shortcuts per app"));
        }
        self.ungrab(app);
        let others = self.keys.len();
        if others + wanted.len() > MAX_GRANTS {
            return Err(format!("grab: at most {MAX_GRANTS} shortcuts in all"));
        }
        let shared: Rc<str> = Rc::from(app);
        let mut out = Vec::with_capacity(wanted.len());
        for w in wanted {
            let (keys, refusal) = self.one(client, &shared, &w, bindings);
            out.push(Grabbed {
                id: w.id,
                keys,
                refusal,
            });
        }
        Ok(out)
    }

    fn one(
        &mut self,
        client: u64,
        app: &Rc<str>,
        w: &Wanted,
        bindings: &[Binding],
    ) -> (String, Option<Refusal>) {
        let invalid = |why: &str| (w.keys.clone(), Some(Refusal::Invalid(why.to_string())));
        if !valid_id(&w.id) {
            return invalid("the shortcut id is empty, too long or has control characters");
        }
        let combo = match KeyCombo::from_str(&w.keys) {
            Ok(c) => c,
            Err(e) => return (w.keys.clone(), Some(Refusal::Invalid(e))),
        };
        let keys = combo.shown();
        if needs_modifier(&combo) {
            return (
                keys,
                Some(Refusal::Invalid(
                    "only function and media keys work without Ctrl, Alt or Super".into(),
                )),
            );
        }
        if let Some(b) = bindings.iter().find(|b| b.combo == combo) {
            return (keys, Some(Refusal::Compositor(b.about())));
        }
        if let Some(g) = self.keys.get(&combo) {
            return (keys, Some(Refusal::App(g.app.to_string())));
        }
        self.keys.insert(
            combo,
            Grab {
                client,
                app: Rc::clone(app),
                id: Rc::from(w.id.as_str()),
            },
        );
        (keys, None)
    }

    pub fn ungrab(&mut self, app: &str) {
        self.keys.retain(|_, g| &*g.app != app);
        self.held.retain(|(_, h)| &*h.app != app);
    }

    pub fn drop_client(&mut self, client: u64) {
        self.keys.retain(|_, g| g.client != client);
        self.held.retain(|(_, h)| h.client != client);
    }

    pub fn press(&mut self, code: u32, mods: Mods, sym: Keysym) -> Option<Hit> {
        let g = self.keys.get(&KeyCombo { mods, sym })?;
        let hit = Hit {
            client: g.client,
            app: Rc::clone(&g.app),
            id: Rc::clone(&g.id),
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
