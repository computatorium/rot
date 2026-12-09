//! The system tray: a StatusNotifierItem host on the shared session-bus
//! connection. `org.kde.StatusNotifierWatcher` is owned here when nobody
//! owns it (and taken over when its owner leaves); otherwise this is a
//! host registered with the existing watcher. One task per item reads its
//! properties and dbusmenu layout, follows its signals and sends complete
//! snapshots to the UI; clicks and menu choices come back as calls made by
//! short tasks on the same connection. Everything runs on the bus worker
//! thread.

use std::collections::HashMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use futures_lite::{Stream, StreamExt, future};
use rot_desktop::abus::{Ev, owner_events, uncached};
use rot_ui::{Menu, Waker};
use zbus::Connection;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedObjectPath;

use crate::Msg;
use crate::dbusmenu;

const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
const MENU_IFACE: &str = "com.canonical.dbusmenu";
const DEFAULT_PATH: &str = "/StatusNotifierItem";
/// Most tray items registered at once; further registrations are refused.
const MAX_ITEMS: usize = 64;
/// Pixmaps kept per icon, and the largest accepted side (pixels).
const MAX_PIXMAPS: usize = 8;
const MAX_PIXMAP_SIDE: u32 = 256;

/// Where the tray's messages go: the UI's waker, or a test's channel.
#[derive(Clone)]
pub struct Tx(Arc<dyn Fn(Msg) -> bool + Send + Sync>);

impl Tx {
    #[cfg(test)]
    fn new(f: impl Fn(Msg) -> bool + Send + Sync + 'static) -> Tx {
        Tx(Arc::new(f))
    }

    pub fn send(&self, m: Msg) -> bool {
        (self.0)(m)
    }
}

impl From<&Waker> for Tx {
    fn from(w: &Waker) -> Tx {
        let w = w.clone();
        Tx(Arc::new(move |m| w.send(m)))
    }
}

// ── items ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// Hidden.
    Passive,
    #[default]
    Active,
    NeedsAttention,
}

impl Status {
    pub fn parse(s: &str) -> Status {
        match s {
            "Passive" => Status::Passive,
            "NeedsAttention" => Status::NeedsAttention,
            _ => Status::Active,
        }
    }
}

/// One pixmap as an item sends it: ARGB32 in network byte order
/// (`A R G B` per pixel, not premultiplied).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixmap {
    pub w: u32,
    pub h: u32,
    pub argb: Vec<u8>,
}

impl Pixmap {
    /// The pixels as straight RGBA, the order [`rot_ui::Image::from_rgba`]
    /// takes.
    pub fn image(&self) -> Option<rot_ui::Image> {
        let mut rgba = Vec::with_capacity(self.argb.len());
        for px in self.argb.as_chunks::<4>().0 {
            let [a, r, g, b] = *px;
            rgba.extend_from_slice(&[r, g, b, a]);
        }
        rot_ui::Image::from_rgba(self.w, self.h, rgba).ok()
    }
}

/// The pixmap closest to `target` pixels (by its larger side); a tie goes
/// to the larger one, which scales down better. Broken pixmaps (wrong
/// byte count, zero size) are skipped.
pub fn pick_pixmap(pixmaps: &[Pixmap], target: u32) -> Option<&Pixmap> {
    pixmaps
        .iter()
        .filter(|p| {
            p.w > 0 && p.h > 0 && p.argb.len() as u64 == u64::from(p.w) * u64::from(p.h) * 4
        })
        .min_by_key(|p| {
            let side = p.w.max(p.h);
            (side.abs_diff(target), u32::MAX - side)
        })
}

/// The size an item's own icon directory is searched at; the image is
/// scaled from the file found.
const OWN_ICON_SIZE: u32 = 48;

/// The icon names to show for `name`: the file in the item's own icon
/// directory `dir` when there is one (an absolute path), then the theme's
/// `name`. Reads the file system, so only for worker threads.
fn icon_chain(name: &str, dir: &str) -> String {
    let own = Some(Path::new(dir)).filter(|p| p.is_absolute());
    match own.and_then(|d| rot_desktop::icons::system().lookup(name, OWN_ICON_SIZE, 1, Some(d))) {
        Some(file) => format!("{};{name}", file.display()),
        None => name.to_string(),
    }
}

/// What the bar needs to know about one item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// `service/path`, the registration string.
    pub id: String,
    pub title: String,
    pub tooltip: String,
    pub status: Status,
    /// Icon names for the image store (see [`rot_ui::Icon::named`]).
    pub icon_name: String,
    pub pixmaps: Vec<Pixmap>,
    pub attention_name: String,
    pub attention_pixmaps: Vec<Pixmap>,
    /// Left click should open the menu (the item has no `Activate`).
    pub is_menu: bool,
    pub menu_path: String,
    pub menu: Option<Menu>,
}

/// The registration string of an item: `arg` is what the item passed to
/// `RegisterStatusNotifierItem` (a bus name, or a path on the caller's
/// connection, or both joined) and `sender` its connection.
pub fn item_id(sender: &str, arg: &str) -> String {
    if arg.starts_with('/') {
        format!("{sender}{arg}")
    } else if arg.contains('/') {
        arg.to_string()
    } else {
        format!("{arg}{DEFAULT_PATH}")
    }
}

/// Bus name and object path of a registration string.
pub fn split_id(id: &str) -> (&str, &str) {
    match id.find('/') {
        Some(i) => (&id[..i], &id[i..]),
        None => (id, DEFAULT_PATH),
    }
}

/// Item text is plain: drop markup and decode the common entities.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .trim()
        .to_string()
}

// ── watcher bookkeeping ─────────────────────────────────────────────────

/// What the watcher knows: registered items and hosts. Pure, so the
/// registration rules are testable without a bus.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatcherState {
    items: Vec<String>,
    hosts: Vec<String>,
}

impl WatcherState {
    /// Register an item; false when it was already known or the limit
    /// (`MAX_ITEMS`) is reached.
    pub fn register_item(&mut self, id: &str) -> bool {
        if self.items.iter().any(|i| i == id) || self.items.len() >= MAX_ITEMS {
            return false;
        }
        self.items.push(id.to_string());
        true
    }

    pub fn register_host(&mut self, name: &str) -> bool {
        if self.hosts.iter().any(|h| h == name) {
            return false;
        }
        self.hosts.push(name.to_string());
        true
    }

    pub fn items(&self) -> &[String] {
        &self.items
    }

    pub fn host_registered(&self) -> bool {
        !self.hosts.is_empty()
    }

    /// A bus name lost its owner: the items it served and whether a host
    /// went with it.
    pub fn owner_lost(&mut self, name: &str) -> (Vec<String>, bool) {
        let gone: Vec<String> = self
            .items
            .iter()
            .filter(|i| split_id(i).0 == name)
            .cloned()
            .collect();
        self.items.retain(|i| !gone.contains(i));
        let hosts = self.hosts.len();
        self.hosts.retain(|h| h != name);
        (gone, self.hosts.len() != hosts)
    }
}

enum Registration {
    Added(String),
}

struct Watcher {
    state: Arc<Mutex<WatcherState>>,
    tx: async_channel::Sender<Registration>,
}

impl Watcher {
    fn lock(&self) -> std::sync::MutexGuard<'_, WatcherState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        service: String,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] em: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        let sender = hdr.sender().map(ToString::to_string).unwrap_or_default();
        let id = item_id(&sender, &service);
        if self.lock().register_item(&id) {
            let _ = self.tx.try_send(Registration::Added(id.clone()));
            Self::status_notifier_item_registered(&em, &id).await?;
            self.registered_status_notifier_items_changed(&em).await?;
        }
        Ok(())
    }

    async fn register_status_notifier_host(
        &self,
        service: String,
        #[zbus(signal_emitter)] em: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        if self.lock().register_host(&service) {
            Self::status_notifier_host_registered(&em).await?;
            self.is_status_notifier_host_registered_changed(&em).await?;
        }
        Ok(())
    }

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.lock().items().to_vec()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        self.lock().host_registered()
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(
        em: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(
        em: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(em: &SignalEmitter<'_>) -> zbus::Result<()>;
}

// ── the host ────────────────────────────────────────────────────────────

type Tasks = HashMap<String, zbus::Task<()>>;

fn spawn_item(conn: &Connection, tasks: &mut Tasks, id: &str, tx: &Tx) {
    let (c, i, t) = (conn.clone(), id.to_string(), tx.clone());
    let task = conn.executor().spawn(
        async move {
            if let Err(e) = item_run(&c, &i, &t).await {
                eprintln!("rot-shell: tray item {i}: {e}");
            }
            t.send(Msg::TrayGone(i));
        },
        "tray item",
    );
    // A re-registration replaces (and so cancels) the old task.
    tasks.insert(id.to_string(), task);
}

fn drop_item(tasks: &mut Tasks, id: &str, tx: &Tx) {
    if tasks.remove(id).is_some() {
        tx.send(Msg::TrayGone(id.to_string()));
    }
}

/// Run the host until the connection is gone. `Err` only for that.
pub async fn run(conn: &Connection, tx: &Tx) -> Result<(), String> {
    let e = |e: zbus::Error| format!("tray: {e}");
    let dbus = zbus::fdo::DBusProxy::new(conn).await.map_err(e)?;
    let host = format!("org.kde.StatusNotifierHost-{}", std::process::id());
    let flags = zbus::fdo::RequestNameFlags::DoNotQueue;
    if let Err(err) = conn
        .request_name_with_flags(host.as_str(), flags.into())
        .await
    {
        eprintln!("rot-shell: tray: cannot claim {host}: {err}");
    }
    let state = Arc::new(Mutex::new(WatcherState::default()));
    let (reg_tx, reg_rx) = async_channel::unbounded();
    conn.object_server()
        .at(
            WATCHER_PATH,
            Watcher {
                state: state.clone(),
                tx: reg_tx,
            },
        )
        .await
        .map_err(e)?;
    let mut tasks = Tasks::new();
    let mut was_owner = None;
    loop {
        let owned = matches!(
            conn.request_name_with_flags(WATCHER_NAME, flags.into())
                .await,
            Ok(zbus::fdo::RequestNameReply::PrimaryOwner
                | zbus::fdo::RequestNameReply::AlreadyOwner)
        );
        if was_owner != Some(owned) {
            eprintln!(
                "rot-shell: tray: {}",
                if owned {
                    "serving org.kde.StatusNotifierWatcher"
                } else {
                    "using the existing org.kde.StatusNotifierWatcher"
                }
            );
        }
        was_owner = Some(owned);
        if owned {
            own(conn, &dbus, &state, &reg_rx, &host, &mut tasks, tx).await?;
        } else {
            other(conn, &dbus, &host, &mut tasks, tx).await?;
        }
        // The watcher changed hands: items re-register with the new one.
        tasks.clear();
        tx.send(Msg::TrayClear);
    }
}

enum Own {
    Reg(Registration),
    Lost(String),
}

/// We are the watcher: items register with us.
async fn own(
    conn: &Connection,
    dbus: &zbus::fdo::DBusProxy<'_>,
    state: &Arc<Mutex<WatcherState>>,
    regs: &async_channel::Receiver<Registration>,
    host: &str,
    tasks: &mut Tasks,
    tx: &Tx,
) -> Result<(), String> {
    let e = |e: zbus::Error| format!("tray: {e}");
    let lock = || state.lock().unwrap_or_else(|e| e.into_inner());
    let em = SignalEmitter::new(conn, WATCHER_PATH).map_err(e)?;
    if lock().register_host(host) {
        Watcher::status_notifier_host_registered(&em)
            .await
            .map_err(e)?;
    }
    let names = dbus.receive_name_owner_changed().await.map_err(e)?;
    let names = names.filter_map(|s| {
        let a = s.args().ok()?;
        a.new_owner()
            .is_none()
            .then(|| Own::Lost(a.name().to_string()))
    });
    let mut ev: Pin<Box<dyn Stream<Item = Own> + '_>> =
        Box::pin(regs.clone().map(Own::Reg).race(names));
    while let Some(next) = ev.next().await {
        match next {
            Own::Reg(Registration::Added(id)) => spawn_item(conn, tasks, &id, tx),
            Own::Lost(name) => {
                let (gone, _) = lock().owner_lost(&name);
                for id in gone {
                    drop_item(tasks, &id, tx);
                    let _ = Watcher::status_notifier_item_unregistered(&em, &id).await;
                }
            }
        }
    }
    Err("D-Bus connection closed".into())
}

enum Other {
    Signal(zbus::Message),
    Owner(bool),
}

/// Somebody else is the watcher: register as a host and follow it.
async fn other(
    conn: &Connection,
    dbus: &zbus::fdo::DBusProxy<'_>,
    host: &str,
    tasks: &mut Tasks,
    tx: &Tx,
) -> Result<(), String> {
    let e = |e: zbus::Error| format!("tray: {e}");
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(WATCHER_NAME)
        .and_then(|b| b.path(WATCHER_PATH))
        .map_err(|e| e.to_string())?
        .build();
    // Subscribed before the list is read: nothing falls in between.
    let sigs = zbus::MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(e)?
        .filter_map(|m| m.ok().map(Other::Signal));
    let (up, owner) = owner_events(dbus, WATCHER_NAME).await.map_err(e)?;
    if !up {
        return Ok(());
    }
    let mut ev: Pin<Box<dyn Stream<Item = Other> + '_>> =
        Box::pin(sigs.race(owner.filter_map(|o| match o {
            Ev::Owner(up) => Some(Other::Owner(up)),
            Ev::Changed => None,
        })));
    let w = uncached(conn, WATCHER_NAME, WATCHER_PATH, WATCHER_NAME)
        .await
        .map_err(e)?;
    if let Err(err) = w.call_method("RegisterStatusNotifierHost", &(host,)).await {
        return Err(format!("tray: registering as a host: {err}"));
    }
    let list: Vec<String> = w
        .get_property("RegisteredStatusNotifierItems")
        .await
        .unwrap_or_default();
    for s in list {
        spawn_item(conn, tasks, &item_id("", &s), tx);
    }
    while let Some(next) = ev.next().await {
        match next {
            Other::Owner(false) => return Ok(()),
            Other::Owner(true) => {}
            Other::Signal(m) => {
                let h = m.header();
                let Ok(arg) = m.body().deserialize::<String>() else {
                    continue;
                };
                match h.member().map(|m| m.as_str()) {
                    Some("StatusNotifierItemRegistered") => {
                        spawn_item(conn, tasks, &item_id("", &arg), tx);
                    }
                    Some("StatusNotifierItemUnregistered") => {
                        drop_item(tasks, &item_id("", &arg), tx);
                    }
                    _ => {}
                }
            }
        }
    }
    Err("D-Bus connection closed".into())
}

// ── one item ────────────────────────────────────────────────────────────

enum W {
    Props,
    Menu,
    Gone,
}

type TypedPixmaps = Vec<(i32, i32, Vec<u8>)>;

fn pixmaps(v: Option<TypedPixmaps>) -> Vec<Pixmap> {
    v.unwrap_or_default()
        .into_iter()
        .filter_map(|(w, h, argb)| {
            let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
            (w > 0 && h > 0 && w <= MAX_PIXMAP_SIDE && h <= MAX_PIXMAP_SIDE).then_some(Pixmap {
                w,
                h,
                argb,
            })
        })
        .take(MAX_PIXMAPS)
        .collect()
}

async fn get<T>(p: &zbus::Proxy<'_>, name: &str) -> Option<T>
where
    T: TryFrom<zbus::zvariant::OwnedValue>,
    T::Error: Into<zbus::Error>,
{
    p.get_property(name).await.ok()
}

async fn read_item(p: &zbus::Proxy<'_>, id: &str) -> Result<Item, String> {
    let status: Option<String> = get(p, "Status").await;
    let icon_name: Option<String> = get(p, "IconName").await;
    let icon_pixmap = get::<TypedPixmaps>(p, "IconPixmap").await;
    if status.is_none() && icon_name.is_none() && icon_pixmap.is_none() {
        return Err("not answering as a StatusNotifierItem".into());
    }
    let title: String = get(p, "Title").await.unwrap_or_default();
    let tip: Option<(String, TypedPixmaps, String, String)> = get(p, "ToolTip").await;
    let tooltip = match tip {
        Some((_, _, t, d)) if !t.is_empty() || !d.is_empty() => {
            let (t, d) = (plain(&t), plain(&d));
            if d.is_empty() || d == t {
                t
            } else if t.is_empty() {
                d
            } else {
                format!("{t}: {d}")
            }
        }
        _ => plain(&title),
    };
    let menu_path = get::<OwnedObjectPath>(p, "Menu")
        .await
        .map(|p| p.to_string())
        .filter(|p| p != "/")
        .unwrap_or_default();
    let theme_path: String = get(p, "IconThemePath").await.unwrap_or_default();
    let attention: String = get(p, "AttentionIconName").await.unwrap_or_default();
    Ok(Item {
        id: id.to_string(),
        title,
        tooltip,
        status: Status::parse(status.as_deref().unwrap_or("Active")),
        icon_name: icon_chain(&icon_name.unwrap_or_default(), &theme_path),
        pixmaps: pixmaps(icon_pixmap),
        attention_name: icon_chain(&attention, &theme_path),
        attention_pixmaps: pixmaps(get(p, "AttentionIconPixmap").await),
        is_menu: get(p, "ItemIsMenu").await.unwrap_or(false),
        menu_path,
        menu: None,
    })
}

/// `AboutToShow(0)`, then the whole layout as a menu.
async fn fetch_menu(conn: &Connection, svc: &str, path: &str) -> Result<Option<Menu>, String> {
    let e = |e: zbus::Error| e.to_string();
    let p = uncached(conn, svc, path, MENU_IFACE).await.map_err(e)?;
    // The answer says whether the layout changed; the layout is read anyway.
    let _ = p.call_method("AboutToShow", &(0i32,)).await;
    let reply = p
        .call_method("GetLayout", &(0i32, -1i32, Vec::<String>::new()))
        .await
        .map_err(e)?;
    let (_rev, layout): (u32, dbusmenu::Layout) = reply
        .body()
        .deserialize()
        .map_err(|err| format!("layout: {err}"))?;
    Ok(dbusmenu::to_menu(&layout.into_node()))
}

async fn item_run(conn: &Connection, id: &str, tx: &Tx) -> Result<(), String> {
    let e = |e: zbus::Error| format!("{e}");
    let (svc, path) = split_id(id);
    let p = uncached(conn, svc, path, ITEM_IFACE).await.map_err(e)?;
    let dbus = zbus::fdo::DBusProxy::new(conn).await.map_err(e)?;
    let sig = |iface: &str, path: Option<&str>| -> Result<zbus::OwnedMatchRule, String> {
        let b = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(svc)
            .and_then(|b| b.interface(iface))
            .map_err(|e| e.to_string())?;
        let b = match path {
            Some(p) => b.path(p).map_err(|e| e.to_string())?,
            None => b,
        };
        Ok(b.build().into())
    };
    // Subscribed before the first read: nothing falls in between.
    let props = zbus::MessageStream::for_match_rule(sig(ITEM_IFACE, Some(path))?, conn, None)
        .await
        .map_err(e)?
        .map(|_| W::Props);
    let menus = zbus::MessageStream::for_match_rule(sig(MENU_IFACE, None)?, conn, None)
        .await
        .map_err(e)?
        .map(|_| W::Menu);
    let owner = dbus
        .receive_name_owner_changed_with_args(&[(0, svc)])
        .await
        .map_err(e)?
        .filter_map(|s| s.args().ok()?.new_owner().is_none().then_some(W::Gone));
    let mut ev: Pin<Box<dyn Stream<Item = W> + Send + '_>> =
        Box::pin(props.race(menus).race(owner));

    let mut last: Option<Item> = None;
    let mut menu: Option<Menu> = None;
    let mut menu_for = String::new();
    let mut refetch = true;
    loop {
        let mut item = read_item(&p, id).await?;
        if !item.menu_path.is_empty() && (refetch || item.menu_path != menu_for) {
            menu = fetch_menu(conn, svc, &item.menu_path)
                .await
                .inspect_err(|e| eprintln!("rot-shell: tray item {id}: menu: {e}"))
                .unwrap_or(None);
            menu_for.clone_from(&item.menu_path);
        } else if item.menu_path.is_empty() {
            menu = None;
        }
        refetch = false;
        item.menu = menu.clone();
        if last.as_ref() != Some(&item) {
            if !tx.send(Msg::TrayItem(Box::new(item.clone()))) {
                return Ok(());
            }
            last = Some(item);
        }
        let mut next = ev.next().await;
        // A burst (animated icons) is one read.
        loop {
            match next {
                Some(W::Props) => {}
                Some(W::Menu) => refetch = true,
                Some(W::Gone) | None => return Ok(()),
            }
            match future::poll_once(ev.next()).await {
                Some(n @ Some(_)) => next = n,
                Some(None) => return Ok(()),
                None => break,
            }
        }
    }
}

// ── what the UI asks for ────────────────────────────────────────────────

fn spawn<F>(conn: &Connection, name: &'static str, f: F)
where
    F: std::future::Future<Output = Result<(), String>> + Send + 'static,
{
    conn.executor()
        .spawn(
            async move {
                if let Err(e) = f.await {
                    eprintln!("rot-shell: tray: {name}: {e}");
                }
            },
            name,
        )
        .detach();
}

/// Call a method of the item: `Activate` (left click) or
/// `SecondaryActivate` (middle), with the screen position of the click.
pub fn activate(conn: &Connection, id: &str, method: &'static str, x: i32, y: i32) {
    let (c, id) = (conn.clone(), id.to_string());
    spawn(conn, method, async move {
        let (svc, path) = split_id(&id);
        let p = uncached(&c, svc, path, ITEM_IFACE)
            .await
            .map_err(|e| e.to_string())?;
        p.call_method(method, &(x, y))
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    });
}

/// `Event(id, "clicked")` for a chosen menu item.
pub fn menu_clicked(conn: &Connection, svc_path: (&str, &str), item: i32) {
    let (c, svc, path) = (conn.clone(), svc_path.0.to_string(), svc_path.1.to_string());
    spawn(conn, "menu click", async move {
        let p = uncached(&c, &svc, &path, MENU_IFACE)
            .await
            .map_err(|e| e.to_string())?;
        let data = zbus::zvariant::Value::from(0i32);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as u32);
        p.call_method("Event", &(item, "clicked", data, now))
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    });
}

/// The menu is about to open: `AboutToShow(0)`, then reread the layout and
/// send it (the item's own signals would do too, but not every item sends
/// them).
pub fn about_to_show(conn: &Connection, id: &str, menu_path: &str, tx: &Tx) {
    let (c, id, mp, tx) = (
        conn.clone(),
        id.to_string(),
        menu_path.to_string(),
        tx.clone(),
    );
    spawn(conn, "AboutToShow", async move {
        let (svc, _) = split_id(&id);
        let menu = fetch_menu(&c, svc, &mp).await?;
        tx.send(Msg::TrayMenu(id, menu));
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_strings_are_normalised() {
        // A path on the caller's connection (libappindicator style).
        assert_eq!(
            item_id(":1.5", "/org/ayatana/item"),
            ":1.5/org/ayatana/item"
        );
        // A well-known name: the default path.
        assert_eq!(
            item_id(":1.5", "org.kde.StatusNotifierItem-9-1"),
            "org.kde.StatusNotifierItem-9-1/StatusNotifierItem"
        );
        // Both given.
        assert_eq!(item_id(":1.5", ":1.7/Foo"), ":1.7/Foo");
        assert_eq!(split_id(":1.7/a/b"), (":1.7", "/a/b"));
        assert_eq!(split_id("name"), ("name", "/StatusNotifierItem"));
    }

    #[test]
    fn watcher_registers_once_and_forgets_vanished_owners() {
        let mut w = WatcherState::default();
        assert!(!w.host_registered());
        assert!(w.register_item(":1.5/StatusNotifierItem"));
        assert!(!w.register_item(":1.5/StatusNotifierItem"), "once");
        assert!(w.register_item(":1.5/Second"));
        assert!(w.register_item(":1.6/StatusNotifierItem"));
        assert!(w.register_host("org.kde.StatusNotifierHost-1"));
        assert!(!w.register_host("org.kde.StatusNotifierHost-1"));
        assert!(w.host_registered());

        let (gone, host) = w.owner_lost(":1.5");
        assert_eq!(gone, [":1.5/StatusNotifierItem", ":1.5/Second"]);
        assert!(!host);
        assert_eq!(w.items(), [":1.6/StatusNotifierItem"]);
        let (gone, host) = w.owner_lost("org.kde.StatusNotifierHost-1");
        assert!(gone.is_empty() && host);
        assert!(!w.host_registered());
        assert_eq!(w.owner_lost(":1.99"), (vec![], false));
    }

    #[test]
    fn items_and_pixmaps_are_bounded() {
        let mut w = WatcherState::default();
        for i in 0..MAX_ITEMS {
            assert!(w.register_item(&format!(":1.{i}/X")));
        }
        assert!(!w.register_item(":1.999/X"));
        assert_eq!(w.items().len(), MAX_ITEMS);

        let mut v: TypedPixmaps = vec![(257, 16, vec![0; 4]), (16, 257, vec![0; 4])];
        v.push((256, 256, vec![0; 4]));
        v.push((-1, 4, vec![]));
        v.extend((0..20).map(|_| (16, 16, vec![0; 4])));
        let kept = pixmaps(Some(v));
        assert_eq!(kept.len(), MAX_PIXMAPS);
        assert!(kept.iter().all(|p| p.w <= 256 && p.h <= 256));
        assert_eq!(kept[0].w, 256);
    }

    fn pm(side: u32) -> Pixmap {
        Pixmap {
            w: side,
            h: side,
            argb: vec![255; (side * side * 4) as usize],
        }
    }

    #[test]
    fn the_closest_pixmap_wins_and_ties_go_larger() {
        let all = [pm(16), pm(24), pm(48)];
        let side = |t| pick_pixmap(&all, t).map(|p| p.w);
        assert_eq!(side(22), Some(24));
        assert_eq!(side(40), Some(48));
        assert_eq!(side(4), Some(16));
        assert_eq!(side(20), Some(24), "20 is 4 from 16 and 24");
        let broken = Pixmap {
            w: 8,
            h: 8,
            argb: vec![0; 3],
        };
        assert_eq!(pick_pixmap(&[broken, pm(32)], 8).map(|p| p.w), Some(32));
        assert!(pick_pixmap(&[], 8).is_none());
    }

    #[test]
    fn argb_pixmaps_become_images_without_touching_the_file_system() {
        let p = Pixmap {
            w: 2,
            h: 1,
            // opaque red; half-transparent white (straight alpha)
            argb: vec![255, 255, 0, 0, 128, 255, 255, 255],
        };
        let img = p.image();
        let img = img.as_ref();
        assert_eq!(img.map(|i| (i.width(), i.height())), Some((2, 1)));
        // Premultiplied RGBA: red stays, white at half alpha is 128 grey.
        assert_eq!(
            img.map(|i| i.data().to_vec()),
            Some(vec![255, 0, 0, 255, 128, 128, 128, 128])
        );
        let short = Pixmap {
            w: 2,
            h: 2,
            argb: vec![0; 4],
        };
        assert!(short.image().is_none());
    }

    #[test]
    fn status_and_tooltip_text() {
        assert_eq!(Status::parse("Passive"), Status::Passive);
        assert_eq!(Status::parse("NeedsAttention"), Status::NeedsAttention);
        assert_eq!(Status::parse("whatever"), Status::Active);
        assert_eq!(plain("<b>Two</b> &amp; <i>more</i>"), "Two & more");
    }

    // ── against a private bus ───────────────────────────────────────────

    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    use rot_desktop::abus::{drive, sleep};
    use zbus::zvariant::{OwnedValue, StructureBuilder, Value};

    /// A private bus (never the real one); `None` without `dbus-daemon`.
    fn private_bus() -> Option<(Child, String)> {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut addr = String::new();
        BufReader::new(child.stdout.take()?)
            .read_line(&mut addr)
            .ok()?;
        Some((child, addr.trim().to_string()))
    }

    type TestTip = (String, Vec<(i32, i32, Vec<u8>)>, String, String);

    struct Sni;

    #[zbus::interface(name = "org.kde.StatusNotifierItem")]
    impl Sni {
        #[zbus(property)]
        fn status(&self) -> String {
            "NeedsAttention".into()
        }
        #[zbus(property)]
        fn icon_name(&self) -> String {
            "mail".into()
        }
        #[zbus(property)]
        fn title(&self) -> String {
            "Mail".into()
        }
        #[zbus(property)]
        fn tool_tip(&self) -> TestTip {
            (
                String::new(),
                vec![],
                "Mail".into(),
                "<b>3</b> unread".into(),
            )
        }
        #[zbus(property)]
        fn menu(&self) -> OwnedObjectPath {
            OwnedObjectPath::try_from("/MenuBar").unwrap()
        }
        #[zbus(property)]
        fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
            vec![(1, 1, vec![255, 1, 2, 3])]
        }
    }

    struct Dm(Arc<Mutex<Vec<i32>>>);

    type TestLayout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));

    #[zbus::interface(name = "com.canonical.dbusmenu")]
    impl Dm {
        fn about_to_show(&self, _id: i32) -> bool {
            false
        }
        fn get_layout(&self, _parent: i32, _depth: i32, _names: Vec<String>) -> TestLayout {
            let props: HashMap<String, Value<'_>> =
                [("label".to_string(), Value::new("_Quit".to_string()))].into();
            let child = Value::Structure(
                StructureBuilder::new()
                    .add_field(1i32)
                    .append_field(Value::new(props))
                    .append_field(Value::new(Vec::<Value<'_>>::new()))
                    .build()
                    .unwrap(),
            );
            (
                7,
                (
                    0,
                    HashMap::new(),
                    vec![OwnedValue::try_from(child).unwrap()],
                ),
            )
        }
        fn event(&self, id: i32, kind: String, _data: Value<'_>, _time: u32) {
            if kind == "clicked" {
                self.0.lock().unwrap().push(id);
            }
        }
    }

    async fn until<T>(mut f: impl AsyncFnMut() -> Option<T>) -> T {
        for _ in 0..1000 {
            if let Some(v) = f().await {
                return v;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out");
    }

    /// The whole host path on a private bus: we own the watcher, an item
    /// registers, its properties and menu reach the UI, a menu click
    /// reaches the item.
    #[test]
    fn registered_items_reach_the_ui_and_menu_clicks_reach_the_item() {
        let Some((mut daemon, addr)) = private_bus() else {
            return;
        };
        let clicked = Arc::new(Mutex::new(Vec::new()));
        let (mtx, mrx) = mpsc::channel::<Msg>();
        let mtx = Mutex::new(mtx);
        let tx = Tx::new(move |m| mtx.lock().unwrap().send(m).is_ok());
        let out = async_io::block_on(async {
            let build = async |serve: bool| {
                let mut b = zbus::connection::Builder::address(addr.as_str())
                    .unwrap()
                    .internal_executor(false);
                if serve {
                    b = b
                        .serve_at("/StatusNotifierItem", Sni)
                        .unwrap()
                        .serve_at("/MenuBar", Dm(clicked.clone()))
                        .unwrap();
                }
                b.build().await.unwrap()
            };
            let host = build(false).await;
            let item = build(true).await;
            let scenario = async {
                // The host claims the watcher name; then the item registers.
                let dbus = zbus::fdo::DBusProxy::new(&item)
                    .await
                    .map_err(|e| e.to_string())?;
                until(async || {
                    dbus.name_has_owner(WATCHER_NAME.try_into().unwrap())
                        .await
                        .ok()
                        .filter(|o| *o)
                })
                .await;
                let w = uncached(&item, WATCHER_NAME, WATCHER_PATH, WATCHER_NAME)
                    .await
                    .map_err(|e| e.to_string())?;
                w.call_method("RegisterStatusNotifierItem", &("/StatusNotifierItem",))
                    .await
                    .map_err(|e| e.to_string())?;
                let it = until(async || match mrx.try_recv() {
                    Ok(Msg::TrayItem(i)) => Some(i),
                    _ => None,
                })
                .await;
                assert_eq!(it.status, Status::NeedsAttention);
                assert_eq!(it.icon_name, "mail");
                assert_eq!(it.tooltip, "Mail: 3 unread");
                assert_eq!(it.pixmaps.len(), 1);
                let menu = it.menu.expect("menu from GetLayout");
                assert_eq!(menu.items[0].label, "&Quit");
                assert_eq!(menu.items[0].command, "1");
                // The id is the item's unique name plus its path.
                let (svc, path) = split_id(&it.id);
                assert_eq!(Some(svc), item.unique_name().map(|n| n.as_str()));
                assert_eq!(path, "/StatusNotifierItem");
                menu_clicked(&host, (svc, "/MenuBar"), 1);
                until(async || clicked.lock().unwrap().first().copied()).await;
                Ok::<(), String>(())
            };
            future::or(
                scenario,
                future::or(run(&host, &tx), future::or(drive(&host), drive(&item))),
            )
            .await
        });
        let _ = daemon.kill();
        let _ = daemon.wait();
        out.unwrap();
    }
}
