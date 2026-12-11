use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use rot_core::chord::Chord;
use rot_core::shortcuts::{self as store, Grant, MAX_PER_APP};
use rot_desktop::wm::Link;
use rot_ui::Waker;
use serde_json::{Value, json};
use zbus::Connection;
use zbus::message::Header;
use zbus::object_server::ObjectServer;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};

use crate::app::Msg;
use crate::portal::{PATH, Request};

const IFACE: &str = "org.freedesktop.impl.portal.GlobalShortcuts";
const FRONTEND: &str = "org.freedesktop.portal.Desktop";
const MAX_SESSIONS: usize = 64;
const MAX_EVENTS: usize = 256;
const SUCCESS: u32 = 0;
const CANCELLED: u32 = 1;
const ENDED: u32 = 2;

type Results = HashMap<String, OwnedValue>;
type Wire = Vec<(String, HashMap<String, OwnedValue>)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    pub id: String,
    pub description: String,
    pub keys: String,
}

pub struct Consent {
    pub handle: String,
    pub app: String,
    pub parent: Option<String>,
    pub wanted: Vec<Want>,
    pub taken: Vec<(String, String)>,
    pub reply: async_channel::Sender<Option<Vec<(String, String)>>>,
}

struct Session {
    handle: String,
    app: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fired {
    app: String,
    id: String,
    pressed: bool,
}

pub struct Shared {
    sessions: Mutex<Vec<Session>>,
    link: Mutex<Option<Link>>,
    events: async_channel::Sender<Fired>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Shared {
    pub fn new() -> (Arc<Shared>, async_channel::Receiver<Fired>) {
        let (events, fired) = async_channel::bounded(MAX_EVENTS);
        let shared = Shared {
            sessions: Mutex::new(Vec::new()),
            link: Mutex::new(None),
            events,
        };
        (Arc::new(shared), fired)
    }

    fn call(&self, req: Value) -> Result<Value, String> {
        let mut link = lock(&self.link);
        if link.is_none() {
            let events = self.events.clone();
            *link = Some(
                Link::open(move |v| {
                    if let Some(f) = fired(&v) {
                        let _ = events.try_send(f);
                    }
                })
                .map_err(|e| e.to_string())?,
            );
        }
        let Some(l) = link.as_mut() else {
            return Err("rot-wm is not reachable".into());
        };
        l.request(req)
            .inspect_err(|_| *link = None)
            .map_err(|e| e.to_string())
    }

    fn app_of(&self, handle: &str) -> Option<String> {
        lock(&self.sessions)
            .iter()
            .find(|s| s.handle == handle)
            .map(|s| s.app.clone())
    }

    fn handles_of(&self, app: &str) -> Vec<String> {
        lock(&self.sessions)
            .iter()
            .filter(|s| s.app == app)
            .map(|s| s.handle.clone())
            .collect()
    }
}

fn fired(v: &Value) -> Option<Fired> {
    if v.get("event")?.as_str()? != "shortcut" {
        return None;
    }
    let d = v.get("data")?;
    Some(Fired {
        app: d.get("app")?.as_str()?.to_string(),
        id: d.get("id")?.as_str()?.to_string(),
        pressed: d.get("pressed")?.as_bool()?,
    })
}

async fn wm(shared: &Arc<Shared>, req: Value) -> Result<Value, String> {
    let (tx, rx) = async_channel::bounded(1);
    let own = Arc::clone(shared);
    std::thread::Builder::new()
        .name("rot-portal wm".into())
        .spawn(move || {
            let _ = tx.send_blocking(own.call(req));
        })
        .map_err(|e| e.to_string())?;
    rx.recv().await.map_err(|e| e.to_string())?
}

async fn from_frontend(conn: &Connection, hdr: &Header<'_>) -> bool {
    let Some(sender) = hdr.sender() else {
        return false;
    };
    let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(FRONTEND) else {
        return false;
    };
    dbus.get_name_owner(name)
        .await
        .is_ok_and(|owner| owner.as_str() == sender.as_str())
}

fn text(o: &HashMap<String, OwnedValue>, key: &str) -> String {
    o.get(key)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| String::try_from(v).ok())
        .unwrap_or_default()
}

fn trigger(xdg: &str) -> String {
    let spec: Vec<String> = xdg
        .split('+')
        .map(|p| match p.trim().to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => "Ctrl".to_string(),
            "LOGO" | "SUPER" | "META" => "Super".to_string(),
            "ALT" => "Alt".to_string(),
            "SHIFT" => "Shift".to_string(),
            _ => p.trim().to_string(),
        })
        .collect();
    Chord::parse(&spec.join("+"))
        .map(|c| c.to_string())
        .unwrap_or_default()
}

fn owned(v: zbus::zvariant::Value<'_>) -> Option<OwnedValue> {
    OwnedValue::try_from(v).ok()
}

fn wire(grants: &[Grant]) -> Wire {
    grants
        .iter()
        .map(|g| {
            let mut o = HashMap::new();
            if let Some(v) = owned(g.description.as_str().into()) {
                o.insert("description".to_string(), v);
            }
            if let Some(v) = owned(g.keys.as_str().into()) {
                o.insert("trigger_description".to_string(), v);
            }
            (g.id.clone(), o)
        })
        .collect()
}

fn shortcuts_result(grants: &[Grant]) -> Results {
    let mut out = Results::new();
    if let Some(v) = owned(wire(grants).into()) {
        out.insert("shortcuts".into(), v);
    }
    out
}

fn stored(app: &str) -> Vec<Grant> {
    store::load()
        .unwrap_or_else(|e| {
            eprintln!("rot-file-chooser: {e}");
            Vec::new()
        })
        .into_iter()
        .filter(|g| g.app == app)
        .collect()
}

async fn grab(shared: &Arc<Shared>, app: &str, grants: &[Grant]) -> Result<Vec<Grant>, String> {
    let list: Vec<Value> = grants
        .iter()
        .map(|g| json!({"id": g.id, "keys": g.keys}))
        .collect();
    let reply = wm(
        shared,
        json!({"request": "grab", "app": app, "shortcuts": list}),
    )
    .await?;
    let bound = reply.as_array().cloned().unwrap_or_default();
    Ok(grants
        .iter()
        .filter_map(|g| {
            let r = bound
                .iter()
                .find(|r| r.get("id").and_then(Value::as_str) == Some(g.id.as_str()))?;
            if r.get("bound").and_then(Value::as_bool) != Some(true) {
                eprintln!(
                    "rot-file-chooser: shortcut {:?} of {}: {}",
                    g.id,
                    store::app_label(app),
                    r.get("reason").and_then(Value::as_str).unwrap_or("refused")
                );
                return None;
            }
            Some(Grant {
                keys: r
                    .get("keys")
                    .and_then(Value::as_str)
                    .unwrap_or(&g.keys)
                    .to_string(),
                ..g.clone()
            })
        })
        .collect())
}

async fn taken(shared: &Arc<Shared>) -> Vec<(String, String)> {
    wm(shared, json!({"request": "bindings"}))
        .await
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|b| {
            Some((
                b.get("keys")?.as_str()?.to_string(),
                b.get("about")?.as_str()?.to_string(),
            ))
        })
        .collect()
}

pub struct Portal {
    pub shared: Arc<Shared>,
    pub tx: Waker,
}

struct SessionObject {
    shared: Arc<Shared>,
    handle: String,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Session")]
impl SessionObject {
    async fn close(&self, #[zbus(object_server)] server: &ObjectServer) {
        let app = {
            let mut s = lock(&self.shared.sessions);
            let app = s
                .iter()
                .find(|x| x.handle == self.handle)
                .map(|x| x.app.clone());
            s.retain(|x| x.handle != self.handle);
            app
        };
        if let Some(app) = app
            && self.shared.handles_of(&app).is_empty()
        {
            let _ = wm(&self.shared, json!({"request": "ungrab", "app": app})).await;
        }
        let _ = server
            .remove::<SessionObject, _>(self.handle.as_str())
            .await;
    }

    #[zbus(property)]
    fn version(&self) -> u32 {
        1
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.GlobalShortcuts")]
impl Portal {
    #[zbus(property)]
    fn version(&self) -> u32 {
        1
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_session(
        &self,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        #[zbus(object_server)] server: &ObjectServer,
        _handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> (u32, Results) {
        if !from_frontend(conn, &hdr).await || app_id.len() > store::MAX_ID {
            return (ENDED, Results::new());
        }
        let handle = session_handle.to_string();
        {
            let mut s = lock(&self.shared.sessions);
            if s.len() >= MAX_SESSIONS || s.iter().any(|x| x.handle == handle) {
                return (ENDED, Results::new());
            }
            s.push(Session {
                handle: handle.clone(),
                app: app_id.to_string(),
            });
        }
        let object = SessionObject {
            shared: Arc::clone(&self.shared),
            handle,
        };
        if !server.at(&session_handle, object).await.unwrap_or(false) {
            return (ENDED, Results::new());
        }
        (SUCCESS, Results::new())
    }

    #[allow(clippy::too_many_arguments)]
    async fn bind_shortcuts(
        &self,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        #[zbus(object_server)] server: &ObjectServer,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        shortcuts: Wire,
        parent_window: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> (u32, Results) {
        if !from_frontend(conn, &hdr).await || shortcuts.len() > MAX_PER_APP {
            return (ENDED, Results::new());
        }
        let Some(app) = self.shared.app_of(session_handle.as_str()) else {
            return (ENDED, Results::new());
        };
        let mut wanted: Vec<Want> = Vec::new();
        for (id, o) in &shortcuts {
            if !store::valid_id(id) || wanted.iter().any(|w| w.id == *id) {
                continue;
            }
            wanted.push(Want {
                id: id.clone(),
                description: store::clean_description(&text(o, "description")),
                keys: trigger(&text(o, "preferred_trigger")),
            });
        }
        let known = stored(&app);
        let all_known = wanted.iter().all(|w| known.iter().any(|g| g.id == w.id));
        let chosen: Vec<Grant> = if all_known {
            known
                .into_iter()
                .filter(|g| wanted.iter().any(|w| w.id == g.id))
                .collect()
        } else {
            for w in &mut wanted {
                if let Some(g) = known.iter().find(|g| g.id == w.id) {
                    w.keys.clone_from(&g.keys);
                }
            }
            let key = handle.to_string();
            let registered = server
                .at(&handle, Request::new(key.clone(), self.tx.clone()))
                .await
                .unwrap_or(false);
            let (reply, answer) = async_channel::bounded(1);
            let ask = Consent {
                handle: key,
                app: app.clone(),
                parent: crate::portal::parent_handle(parent_window),
                wanted: wanted.clone(),
                taken: taken(&self.shared).await,
                reply,
            };
            let got = if self.tx.send(Msg::Consent(Box::new(ask))) {
                answer.recv().await.ok().flatten()
            } else {
                None
            };
            if registered {
                let _ = server.remove::<Request, _>(&handle).await;
            }
            let Some(keys) = got else {
                return (CANCELLED, Results::new());
            };
            wanted
                .iter()
                .filter_map(|w| {
                    let k = keys.iter().find(|(id, _)| *id == w.id)?.1.clone();
                    (!k.is_empty()).then(|| Grant {
                        app: app.clone(),
                        id: w.id.clone(),
                        description: w.description.clone(),
                        keys: k,
                    })
                })
                .collect()
        };
        let bound = match grab(&self.shared, &app, &chosen).await {
            Ok(b) => b,
            Err(e) => {
                eprintln!("rot-file-chooser: global shortcuts: {e}");
                return (ENDED, Results::new());
            }
        };
        if let Err(e) = store::replace_app(&app, bound.clone()) {
            eprintln!("rot-file-chooser: {e}");
        }
        (SUCCESS, shortcuts_result(&bound))
    }

    async fn list_shortcuts(
        &self,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        _handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
    ) -> (u32, Results) {
        if !from_frontend(conn, &hdr).await {
            return (ENDED, Results::new());
        }
        match self.shared.app_of(session_handle.as_str()) {
            Some(app) => (SUCCESS, shortcuts_result(&stored(&app))),
            None => (ENDED, Results::new()),
        }
    }
}

pub async fn forward(
    conn: Connection,
    shared: Arc<Shared>,
    fired: async_channel::Receiver<Fired>,
) -> Result<(), String> {
    while let Ok(f) = fired.recv().await {
        let signal = if f.pressed {
            "Activated"
        } else {
            "Deactivated"
        };
        for handle in shared.handles_of(&f.app) {
            let Ok(path) = OwnedObjectPath::try_from(handle) else {
                continue;
            };
            let options: HashMap<String, OwnedValue> = HashMap::new();
            let body = (
                path,
                f.id.as_str(),
                rot_core::locale::unix_millis(),
                options,
            );
            conn.emit_signal(None::<&str>, PATH, IFACE, signal, &body)
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
