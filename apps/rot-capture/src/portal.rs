use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, anyhow};
use rot_desktop::abus;
use zbus::Connection;
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use crate::desk;
use crate::overlay::{Mode, Purpose};
use crate::shot::{self, config, grab_all, resolve, select};
use rot_capture::deliver::{self, Out, Target as Dest};
use rot_capture::media::ImageFormat;

const NAME: &str = "org.freedesktop.impl.portal.desktop.rot.capture";
const FRONTEND: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SUCCESS: u32 = 0;
const CANCELLED: u32 = 1;
const ENDED: u32 = 2;

type Results = HashMap<String, OwnedValue>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Screenshot { interactive: bool },
    Color,
}

enum Answer {
    Picture(std::path::PathBuf),
    Color([u8; 4]),
    Cancelled,
    Failed(String),
}

struct Job {
    kind: Kind,
    closed: Arc<AtomicBool>,
    reply: async_channel::Sender<Answer>,
}

struct Request {
    closed: Arc<AtomicBool>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

struct Screenshot {
    jobs: async_channel::Sender<Job>,
}

fn flag(options: &HashMap<String, OwnedValue>, key: &str) -> bool {
    options
        .get(key)
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}

fn owned(v: Value<'_>) -> Option<OwnedValue> {
    v.try_to_owned().ok()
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

impl Screenshot {
    async fn ask(
        &self,
        conn: &Connection,
        hdr: &Header<'_>,
        handle: ObjectPath<'_>,
        kind: Kind,
    ) -> (u32, Results) {
        let server = conn.object_server();
        if !from_frontend(conn, hdr).await {
            eprintln!("rot-capture: portal: refused a request that did not come from {FRONTEND}");
            return (ENDED, Results::new());
        }
        let closed = Arc::new(AtomicBool::new(false));
        let registered = server
            .at(
                &handle,
                Request {
                    closed: closed.clone(),
                },
            )
            .await
            .unwrap_or(false);
        let (reply, answer) = async_channel::bounded(1);
        let job = Job {
            kind,
            closed: closed.clone(),
            reply,
        };
        let got = match self.jobs.send(job).await {
            Ok(()) => answer.recv().await.unwrap_or(Answer::Failed(String::new())),
            Err(_) => Answer::Failed(String::new()),
        };
        if registered {
            let _ = server.remove::<Request, _>(&handle).await;
        }
        let mut out = Results::new();
        let code = match got {
            _ if closed.load(Ordering::SeqCst) => CANCELLED,
            Answer::Picture(p) => {
                if let Some(v) = owned(Value::from(rot_core::uri::file_uri(&p))) {
                    out.insert("uri".into(), v);
                }
                SUCCESS
            }
            Answer::Color([r, g, b, _]) => {
                let c = |v: u8| f64::from(v) / 255.0;
                if let Some(v) = owned(Value::from((c(r), c(g), c(b)))) {
                    out.insert("color".into(), v);
                }
                SUCCESS
            }
            Answer::Cancelled => CANCELLED,
            Answer::Failed(why) => {
                if !why.is_empty() {
                    eprintln!("rot-capture: portal: {why}");
                }
                ENDED
            }
        };
        (code, out)
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl Screenshot {
    #[zbus(property)]
    fn version(&self) -> u32 {
        2
    }

    async fn screenshot(
        &self,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] hdr: Header<'_>,
        handle: ObjectPath<'_>,
        _app_id: &str,
        _parent_window: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, Results) {
        let interactive =
            flag(&options, "interactive") || !flag(&options, "permission_store_checked");
        self.ask(conn, &hdr, handle, Kind::Screenshot { interactive })
            .await
    }

    async fn pick_color(
        &self,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] hdr: Header<'_>,
        handle: ObjectPath<'_>,
        _app_id: &str,
        _parent_window: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> (u32, Results) {
        self.ask(conn, &hdr, handle, Kind::Color).await
    }
}

fn shoot(interactive: bool) -> Result<Answer> {
    let cfg = config().value.screenshot;
    let mut g = grab_all(cfg.cursor)?;
    let px = if interactive {
        let Some(outcome) = select(
            &g.screens,
            &g.layout.windows,
            Purpose::Shot,
            Mode::Region,
            cfg.loupe,
        )?
        else {
            return Ok(Answer::Cancelled);
        };
        resolve(&mut g, &outcome.picked, cfg.cursor)?
    } else {
        let area = g
            .screens
            .iter()
            .map(|s| s.area)
            .reduce(|a, b| a.union(&b))
            .ok_or_else(|| anyhow!("there is no screen"))?;
        desk::compose(&g.screens, area).ok_or_else(|| anyhow!("there is no screen"))?
    };
    drop(g);
    let done = deliver::deliver(
        &px,
        &Out {
            brand: deliver::CAPTURE,
            format: ImageFormat::Png,
            quality: cfg.quality,
            target: Dest::Folder {
                dir: cfg.dir(),
                pattern: cfg.filename.clone(),
            },
            copy: false,
        },
    )?;
    done.path
        .map(Answer::Picture)
        .ok_or_else(|| anyhow!("the screenshot was not saved"))
}

fn work(job: &Job) -> Answer {
    if job.closed.load(Ordering::SeqCst) {
        return Answer::Cancelled;
    }
    let r = match job.kind {
        Kind::Screenshot { interactive } => shoot(interactive),
        Kind::Color => shot::pick_colour().map(|c| c.map_or(Answer::Cancelled, Answer::Color)),
    };
    r.unwrap_or_else(|e| Answer::Failed(format!("{e:#}")))
}

pub fn serve() -> Result<()> {
    let (tx, rx) = async_channel::unbounded::<Job>();
    let conn = async_io::block_on(abus::connect(false, |b| {
        b.name(NAME)?.serve_at(PATH, Screenshot { jobs: tx })
    }))
    .map_err(|e| anyhow!("cannot claim {NAME} on the session bus: {e}"))?;
    let driver = conn.clone();
    std::thread::spawn(move || {
        if let Err(e) = async_io::block_on(abus::drive(&driver)) {
            eprintln!("rot-capture: portal: {e}");
        }
    });
    while let Ok(job) = rx.recv_blocking() {
        let answer = work(&job);
        let _ = job.reply.send_blocking(answer);
    }
    Ok(())
}
