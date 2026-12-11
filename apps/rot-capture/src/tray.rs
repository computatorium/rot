use std::collections::HashMap;

use anyhow::{Result, anyhow};
use futures_lite::future;
use rot_desktop::abus;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, StructureBuilder, Value};

use crate::record::{Control, Ev};

pub const BUS_NAME: &str = "org.rot.Capture";
const CONTROL_PATH: &str = "/org/rot/Capture";
const CONTROL_IFACE: &str = "org.rot.Capture1";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";

const MENU_PAUSE: i32 = 1;
const MENU_STOP: i32 = 2;

struct Remote {
    tx: async_channel::Sender<Ev>,
}

impl Remote {
    async fn send(&self, c: Control) {
        let _ = self.tx.send(Ev::Control(c)).await;
    }
}

#[zbus::interface(name = "org.rot.Capture1")]
impl Remote {
    async fn stop(&self) {
        self.send(Control::Stop).await;
    }

    async fn pause(&self) {
        self.send(Control::Pause).await;
    }

    async fn resume(&self) {
        self.send(Control::Resume).await;
    }

    async fn toggle_pause(&self) {
        self.send(Control::PauseOrResume).await;
    }
}

type Pixmap = (i32, i32, Vec<u8>);
type ToolTip = (String, Vec<Pixmap>, String, String);

struct Item {
    remote: Remote,
    paused: bool,
}

impl Item {
    fn caption(&self) -> &'static str {
        if self.paused {
            "Recording paused"
        } else {
            "Recording"
        }
    }
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    async fn activate(&self, _x: i32, _y: i32) {
        self.remote.send(Control::Stop).await;
    }

    async fn secondary_activate(&self, _x: i32, _y: i32) {
        self.remote.send(Control::PauseOrResume).await;
    }

    async fn context_menu(&self, _x: i32, _y: i32) {}

    async fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "rot-capture"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        self.caption()
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        if self.paused { "Active" } else { "NeedsAttention" }
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        if self.paused {
            "media-playback-pause"
        } else {
            "media-record"
        }
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        "media-record"
    }

    #[zbus(property)]
    fn tool_tip(&self) -> ToolTip {
        (
            String::new(),
            Vec::new(),
            self.caption().to_string(),
            "Click to stop and save; middle-click to pause or resume".to_string(),
        )
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(MENU_PATH).unwrap_or_default()
    }

    #[zbus(signal)]
    async fn new_title(em: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_icon(em: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_status(em: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(em: &SignalEmitter<'_>) -> zbus::Result<()>;
}

struct Menu {
    remote: Remote,
    paused: bool,
    revision: u32,
}

fn owned(v: Value<'_>) -> Option<OwnedValue> {
    v.try_to_owned().ok()
}

impl Menu {
    fn props(&self, id: i32) -> HashMap<String, OwnedValue> {
        let label = match id {
            MENU_PAUSE if self.paused => "Resume",
            MENU_PAUSE => "Pause",
            MENU_STOP => "Stop and save",
            _ => "",
        };
        let mut m = HashMap::new();
        if id == 0 {
            if let Some(v) = owned(Value::from("submenu")) {
                m.insert("children-display".to_string(), v);
            }
        } else if let Some(v) = owned(Value::from(label)) {
            m.insert("label".to_string(), v);
        }
        m
    }

    fn node(&self, id: i32, children: Vec<OwnedValue>) -> Option<Value<'static>> {
        let props = self.props(id);
        let s = StructureBuilder::new()
            .add_field(id)
            .add_field(props)
            .add_field(children)
            .build()
            .ok()?;
        Some(Value::Structure(s))
    }

    fn layout(&self) -> Option<Value<'static>> {
        let kids = [MENU_PAUSE, MENU_STOP]
            .into_iter()
            .filter_map(|id| self.node(id, Vec::new()).and_then(owned))
            .collect();
        self.node(0, kids)
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    fn get_layout(
        &self,
        _parent: i32,
        _depth: i32,
        _names: Vec<String>,
    ) -> zbus::fdo::Result<(u32, OwnedValue)> {
        let layout = self
            .layout()
            .and_then(owned)
            .ok_or_else(|| zbus::fdo::Error::Failed("the menu could not be built".into()))?;
        Ok((self.revision, layout))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        ids.into_iter().map(|id| (id, self.props(id))).collect()
    }

    fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<OwnedValue> {
        self.props(id)
            .remove(name)
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("no property {name}")))
    }

    async fn event(&self, id: i32, event_id: &str, _data: Value<'_>, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        match id {
            MENU_PAUSE => self.remote.send(Control::PauseOrResume).await,
            MENU_STOP => self.remote.send(Control::Stop).await,
            _ => {}
        }
    }

    async fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, ev, _, _) in &events {
            if ev == "clicked" {
                match *id {
                    MENU_PAUSE => self.remote.send(Control::PauseOrResume).await,
                    MENU_STOP => self.remote.send(Control::Stop).await,
                    _ => {}
                }
            }
        }
        Vec::new()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(signal)]
    async fn layout_updated(em: &SignalEmitter<'_>, revision: u32, parent: i32)
    -> zbus::Result<()>;
}

pub fn busy() -> bool {
    abus::block_on_bus(false, async |conn| {
        let dbus = zbus::fdo::DBusProxy::new(conn)
            .await
            .map_err(|e| e.to_string())?;
        let name = zbus::names::BusName::try_from(BUS_NAME).map_err(|e| e.to_string())?;
        dbus.name_has_owner(name).await.map_err(|e| e.to_string())
    })
    .unwrap_or(false)
}

pub fn call(c: Control) -> Result<()> {
    let method = match c {
        Control::Stop => "Stop",
        Control::Pause => "Pause",
        Control::Resume => "Resume",
        Control::PauseOrResume => "TogglePause",
    };
    abus::block_on_bus(false, async |conn| {
        conn.call_method(Some(BUS_NAME), CONTROL_PATH, Some(CONTROL_IFACE), method, &())
            .await
            .map(|_| ())
            .map_err(|e| format!("the recording did not answer: {e}"))
    })
    .map_err(|e| anyhow!(e))
}

async fn show(conn: &zbus::Connection, paused: bool) -> zbus::Result<()> {
    let server = conn.object_server();
    let item = server.interface::<_, Item>(ITEM_PATH).await?;
    item.get_mut().await.paused = paused;
    let em = item.signal_emitter();
    Item::new_icon(em).await?;
    Item::new_title(em).await?;
    Item::new_tool_tip(em).await?;
    Item::new_status(em, if paused { "Active" } else { "NeedsAttention" }).await?;
    let menu = server.interface::<_, Menu>(MENU_PATH).await?;
    let revision = {
        let mut m = menu.get_mut().await;
        m.paused = paused;
        m.revision += 1;
        m.revision
    };
    Menu::layout_updated(menu.signal_emitter(), revision, 0).await
}

async fn announce(conn: &zbus::Connection) {
    let r = conn
        .call_method(
            Some(WATCHER),
            WATCHER_PATH,
            Some(WATCHER),
            "RegisterStatusNotifierItem",
            &(ITEM_PATH,),
        )
        .await;
    if let Err(e) = r {
        eprintln!("rot-capture: no panel shows the recording indicator: {e}");
    }
}

pub fn serve(
    tx: async_channel::Sender<Ev>,
    rx: async_channel::Receiver<Ev>,
    mut apply: impl FnMut(Control),
) -> Result<Option<String>> {
    let remote = |tx: &async_channel::Sender<Ev>| Remote { tx: tx.clone() };
    let (a, b, c) = (remote(&tx), remote(&tx), remote(&tx));
    async_io::block_on(async move {
        let conn = abus::connect(false, |builder| {
            builder
                .name(BUS_NAME)?
                .serve_at(CONTROL_PATH, a)?
                .serve_at(
                    ITEM_PATH,
                    Item {
                        remote: b,
                        paused: false,
                    },
                )?
                .serve_at(
                    MENU_PATH,
                    Menu {
                        remote: c,
                        paused: false,
                        revision: 1,
                    },
                )
        })
        .await
        .map_err(|e| anyhow!("cannot claim {BUS_NAME} on the session bus: {e}"))?;
        let body = async {
            announce(&conn).await;
            let mut paused = false;
            loop {
                let ev = rx
                    .recv()
                    .await
                    .map_err(|_| "the recording ended unexpectedly".to_string())?;
                let c = match ev {
                    Ev::Control(Control::PauseOrResume) if paused => Control::Resume,
                    Ev::Control(Control::PauseOrResume) => Control::Pause,
                    Ev::Control(c) => c,
                    Ev::Captured(why) | Ev::Failed(why) => return Ok(Some(why)),
                };
                match c {
                    Control::Stop => return Ok(None),
                    Control::Pause | Control::Resume => {
                        let now = c == Control::Pause;
                        if now != paused {
                            paused = now;
                            apply(c);
                            if let Err(e) = show(&conn, paused).await {
                                eprintln!("rot-capture: indicator: {e}");
                            }
                        }
                    }
                    Control::PauseOrResume => {}
                }
            }
        };
        let r: Result<Option<String>, String> =
            future::or(body, async { abus::drive(&conn).await.map(|()| None) }).await;
        r.map_err(|e| anyhow!(e))
    })
}
