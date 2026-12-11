use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use rot_core::chord::Chord;
use rot_core::shortcuts::{self as store, Grant, MAX_PER_APP};
use rot_desktop::wm::{Activation, BindingInfo, Error, Grabbed, Link, Refusal, Wanted};
use rot_ui::Waker;
use zbus::Connection;
use zbus::message::Header;
use zbus::object_server::ObjectServer;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};

use crate::app::Msg;
use crate::portal::{PATH, Request};

const IFACE: &str = "org.freedesktop.impl.portal.GlobalShortcuts";
const FRONTEND: &str = "org.freedesktop.portal.Desktop";
const SESSIONS: &str = "/org/freedesktop/portal/desktop/session/";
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

pub struct Taken {
    pub keys: String,
    pub owner: String,
}

pub struct Consent {
    pub handle: String,
    pub app: String,
    pub parent: Option<String>,
    pub wanted: Vec<Want>,
    pub taken: Vec<Taken>,
    pub reply: async_channel::Sender<Option<Vec<(String, String)>>>,
}

struct Session {
    handle: String,
    app: String,
}

pub struct Shared {
    sessions: Mutex<Vec<Session>>,
    link: Mutex<Option<Link>>,
    events: async_channel::Sender<Activation>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn wanted(grants: &[Grant]) -> Vec<Wanted> {
    grants
        .iter()
        .map(|g| Wanted {
            id: g.id.clone(),
            keys: g.keys.clone(),
        })
        .collect()
}

impl Shared {
    pub fn new() -> (Arc<Shared>, async_channel::Receiver<Activation>) {
        let (events, fired) = async_channel::bounded(MAX_EVENTS);
        let shared = Shared {
            sessions: Mutex::new(Vec::new()),
            link: Mutex::new(None),
            events,
        };
        (Arc::new(shared), fired)
    }

    fn apps(&self) -> Vec<String> {
        let mut apps: Vec<String> = lock(&self.sessions).iter().map(|s| s.app.clone()).collect();
        apps.sort();
        apps.dedup();
        apps
    }

    fn with_link<T>(&self, f: impl FnOnce(&mut Link) -> Result<T, Error>) -> Result<T, String> {
        let mut link = lock(&self.link);
        if link.is_none() {
            let events = self.events.clone();
            let mut fresh = Link::open(move |e| {
                if let Some(a) = Activation::of(&e) {
                    let _ = events.try_send(a);
                }
            })
            .map_err(|e| e.to_string())?;
            for app in self.apps() {
                if let Err(e) = fresh.grab(&app, wanted(&stored(&app))) {
                    eprintln!("rot-file-chooser: restoring the shortcuts of {app}: {e}");
                }
            }
            *link = Some(fresh);
        }
        let Some(l) = link.as_mut() else {
            return Err("rot-wm is not reachable".into());
        };
        f(l).map_err(|e| {
            *link = None;
            e.to_string()
        })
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

async fn wm<T: Send + 'static>(
    shared: &Arc<Shared>,
    f: impl FnOnce(&mut Link) -> Result<T, Error> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = async_channel::bounded(1);
    let own = Arc::clone(shared);
    std::thread::Builder::new()
        .name("rot-portal wm".into())
        .spawn(move || {
            let _ = tx.send_blocking(own.with_link(f));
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

async fn host_app(conn: &Connection, session: &str) -> Option<String> {
    let sender = session.strip_prefix(SESSIONS)?.split('/').next()?;
    let unique = format!(":{}", sender.replace('_', "."));
    let name = zbus::names::BusName::try_from(unique.as_str()).ok()?;
    let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
    let pid = dbus.get_connection_unix_process_id(name).await.ok()?;
    store::host_app_of(pid)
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

fn shortcuts_result(grants: &[Grant]) -> Results {
    let list: Wire = grants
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
        .collect();
    let mut out = Results::new();
    if let Some(v) = owned(list.into()) {
        out.insert("shortcuts".into(), v);
    }
    out
}

fn all_grants() -> Vec<Grant> {
    store::load().unwrap_or_else(|e| {
        eprintln!("rot-file-chooser: {e}");
        Vec::new()
    })
}

fn stored(app: &str) -> Vec<Grant> {
    all_grants().into_iter().filter(|g| g.app == app).collect()
}

fn active(app: &str, grants: Vec<Grant>, bound: &[Grabbed]) -> (Vec<Grant>, Vec<Grant>) {
    let mut keep = Vec::new();
    let mut live = Vec::new();
    for g in grants {
        let Some(b) = bound.iter().find(|b| b.id == g.id) else {
            continue;
        };
        match &b.refusal {
            None => {
                let g = Grant {
                    keys: b.keys.clone(),
                    ..g
                };
                live.push(g.clone());
                keep.push(g);
            }
            Some(Refusal::Invalid(why)) => {
                eprintln!("rot-file-chooser: shortcut {:?} of {app}: {why}", g.id);
            }
            Some(r) => {
                eprintln!("rot-file-chooser: shortcut {:?} of {app}: {r}", g.id);
                keep.push(g);
            }
        }
    }
    (keep, live)
}

async fn taken(shared: &Arc<Shared>, app: &str) -> Vec<Taken> {
    let rot = wm(shared, |l: &mut Link| l.bindings())
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|b: BindingInfo| Taken {
            keys: b.keys,
            owner: format!("Rot: {}", b.about),
        });
    let apps = all_grants()
        .into_iter()
        .filter(|g| g.app != app)
        .map(|g| Taken {
            keys: g.keys,
            owner: store::app_label(&g.app),
        });
    rot.chain(apps).collect()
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
            let _ = wm(&self.shared, move |l: &mut Link| l.ungrab(&app)).await;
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

impl Portal {
    async fn consent(
        &self,
        server: &ObjectServer,
        handle: &ObjectPath<'_>,
        app: &str,
        parent: Option<String>,
        wanted: Vec<Want>,
    ) -> Option<Vec<(String, String)>> {
        let key = handle.to_string();
        let registered = server
            .at(handle, Request::new(key.clone(), self.tx.clone()))
            .await
            .unwrap_or(false);
        let (reply, answer) = async_channel::bounded(1);
        let ask = Consent {
            handle: key,
            app: app.to_string(),
            parent,
            wanted,
            taken: taken(&self.shared, app).await,
            reply,
        };
        let got = if self.tx.send(Msg::Consent(Box::new(ask))) {
            answer.recv().await.ok().flatten()
        } else {
            None
        };
        if registered {
            let _ = server.remove::<Request, _>(handle).await;
        }
        got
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
        if !from_frontend(conn, &hdr).await || !store::valid_id(app_id) && !app_id.is_empty() {
            return (ENDED, Results::new());
        }
        let app = if app_id.is_empty() {
            match host_app(conn, session_handle.as_str()).await {
                Some(a) => a,
                None => {
                    eprintln!(
                        "rot-file-chooser: refusing global shortcuts to a program that is neither sandboxed nor started as an app"
                    );
                    return (ENDED, Results::new());
                }
            }
        } else {
            app_id.to_string()
        };
        let handle = session_handle.to_string();
        {
            let mut s = lock(&self.shared.sessions);
            if s.len() >= MAX_SESSIONS || s.iter().any(|x| x.handle == handle) {
                return (ENDED, Results::new());
            }
            s.push(Session {
                handle: handle.clone(),
                app,
            });
        }
        let object = SessionObject {
            shared: Arc::clone(&self.shared),
            handle: handle.clone(),
        };
        if !server.at(&session_handle, object).await.unwrap_or(false) {
            lock(&self.shared.sessions).retain(|x| x.handle != handle);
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
        let mut want: Vec<Want> = Vec::new();
        for (id, o) in &shortcuts {
            if !store::valid_id(id) || want.iter().any(|w| w.id == *id) {
                continue;
            }
            want.push(Want {
                id: id.clone(),
                description: store::clean_description(&text(o, "description")),
                keys: trigger(&text(o, "preferred_trigger")),
            });
        }
        let known = stored(&app);
        let same =
            want.len() == known.len() && want.iter().all(|w| known.iter().any(|g| g.id == w.id));
        let chosen: Vec<Grant> = if same {
            known
        } else {
            for w in &mut want {
                if let Some(g) = known.iter().find(|g| g.id == w.id) {
                    w.keys.clone_from(&g.keys);
                }
            }
            let parent = crate::portal::parent_handle(parent_window);
            let Some(keys) = self
                .consent(server, &handle, &app, parent, want.clone())
                .await
            else {
                return (CANCELLED, Results::new());
            };
            want.iter()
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
        let request = wanted(&chosen);
        let target = app.clone();
        let bound = match wm(&self.shared, move |l: &mut Link| l.grab(&target, request)).await {
            Ok(b) => b,
            Err(e) => {
                eprintln!("rot-file-chooser: global shortcuts: {e}");
                return (ENDED, Results::new());
            }
        };
        let (keep, live) = active(&app, chosen, &bound);
        if let Err(e) = store::replace_app(&app, keep) {
            eprintln!("rot-file-chooser: {e}");
        }
        (SUCCESS, shortcuts_result(&live))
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
    fired: async_channel::Receiver<Activation>,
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
