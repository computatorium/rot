use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use rot_ui::Waker;
use zbus::object_server::ObjectServer;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use crate::app::Msg;

pub const NAME: &str = "org.freedesktop.impl.portal.desktop.rot";
pub const PATH: &str = "/org/freedesktop/portal/desktop";

const SUCCESS: u32 = 0;
const CANCELLED: u32 = 1;
const ENDED: u32 = 2;

pub type Rule = (u32, String);
pub type PortalFilter = (String, Vec<Rule>);
pub type PortalChoice = (String, String, Vec<(String, String)>, String);
type Results = HashMap<String, OwnedValue>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Open,
    Save,
    SaveFiles,
}

#[derive(Debug, Default)]
pub struct Options {
    pub accept_label: Option<String>,
    pub multiple: bool,
    pub directory: bool,
    pub filters: Vec<PortalFilter>,
    pub current_filter: Option<PortalFilter>,
    pub choices: Vec<PortalChoice>,
    pub current_name: Option<String>,
    pub current_folder: Option<PathBuf>,
    pub current_file: Option<PathBuf>,
    pub files: Vec<PathBuf>,
}

pub enum Outcome {
    Chosen(Answer),
    Cancelled,
    Failed,
}

pub struct Ask {
    pub handle: String,
    pub kind: Kind,
    pub parent: Option<String>,
    pub title: String,
    pub options: Options,
    pub reply: async_channel::Sender<Outcome>,
}

pub struct Answer {
    pub paths: Vec<PathBuf>,
    pub filter: Option<PortalFilter>,
    pub choices: Vec<(String, String)>,
}

fn take<T: TryFrom<OwnedValue>>(o: &mut HashMap<String, OwnedValue>, key: &str) -> Option<T> {
    o.remove(key).and_then(|v| T::try_from(v).ok())
}

fn bytes_path(b: Vec<u8>) -> Option<PathBuf> {
    let mut b = b;
    while b.last() == Some(&0) {
        b.pop();
    }
    (!b.is_empty()).then(|| PathBuf::from(OsString::from_vec(b)))
}

fn parse(mut o: HashMap<String, OwnedValue>) -> Options {
    Options {
        accept_label: take::<String>(&mut o, "accept_label").map(|l| unmnemonic(&l)),
        multiple: take(&mut o, "multiple").unwrap_or(false),
        directory: take(&mut o, "directory").unwrap_or(false),
        filters: take(&mut o, "filters").unwrap_or_default(),
        current_filter: take(&mut o, "current_filter"),
        choices: take(&mut o, "choices").unwrap_or_default(),
        current_name: take::<String>(&mut o, "current_name").and_then(|n| {
            std::path::Path::new(&n)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
        }),
        current_folder: take::<Vec<u8>>(&mut o, "current_folder").and_then(bytes_path),
        current_file: take::<Vec<u8>>(&mut o, "current_file").and_then(bytes_path),
        files: take::<Vec<Vec<u8>>>(&mut o, "files")
            .unwrap_or_default()
            .into_iter()
            .filter_map(bytes_path)
            .collect(),
    }
}

fn unmnemonic(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '_' {
            out.push(c);
        } else if chars.peek() == Some(&'_') {
            out.push('_');
            chars.next();
        }
    }
    out
}

pub(crate) fn parent_handle(parent_window: &str) -> Option<String> {
    parent_window
        .strip_prefix("wayland:")
        .and_then(rot_ui::foreign_handle)
        .map(str::to_string)
}

fn owned(v: Value<'_>) -> Option<OwnedValue> {
    OwnedValue::try_from(v).ok()
}

fn results(kind: Kind, a: Answer) -> Results {
    let mut out = Results::new();
    let uris: Vec<String> = a.paths.iter().map(|p| rot_core::uri::file_uri(p)).collect();
    if let Some(v) = owned(Value::from(uris)) {
        out.insert("uris".into(), v);
    }
    if !a.choices.is_empty()
        && let Some(v) = owned(Value::from(a.choices))
    {
        out.insert("choices".into(), v);
    }
    if kind == Kind::Open
        && let Some(v) = owned(Value::from(true))
    {
        out.insert("writable".into(), v);
    }
    if kind != Kind::SaveFiles
        && let Some(f) = a.filter
        && let Some(v) = owned(Value::from(f))
    {
        out.insert("current_filter".into(), v);
    }
    out
}

pub(crate) struct Request {
    handle: String,
    tx: Waker,
}

impl Request {
    pub(crate) fn new(handle: String, tx: Waker) -> Request {
        Request { handle, tx }
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    fn close(&self) {
        self.tx.send(Msg::Close(self.handle.clone()));
    }
}

struct Chooser {
    tx: Waker,
}

impl Chooser {
    async fn ask(
        &self,
        server: &ObjectServer,
        kind: Kind,
        handle: ObjectPath<'_>,
        parent_window: &str,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, Results) {
        let key = handle.to_string();
        let request = Request {
            handle: key.clone(),
            tx: self.tx.clone(),
        };
        let registered = server.at(&handle, request).await.unwrap_or(false);
        let (reply, answer) = async_channel::bounded(1);
        let ask = Ask {
            handle: key,
            kind,
            parent: parent_handle(parent_window),
            title,
            options: parse(options),
            reply,
        };
        let out = if self.tx.send(Msg::Ask(Box::new(ask))) {
            match answer.recv().await {
                Ok(Outcome::Chosen(a)) => (SUCCESS, results(kind, a)),
                Ok(Outcome::Cancelled) => (CANCELLED, Results::new()),
                Ok(Outcome::Failed) | Err(_) => (ENDED, Results::new()),
            }
        } else {
            (ENDED, Results::new())
        };
        if registered {
            let _ = server.remove::<Request, _>(&handle).await;
        }
        out
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl Chooser {
    #[zbus(property)]
    fn version(&self) -> u32 {
        4
    }

    async fn open_file(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        handle: ObjectPath<'_>,
        _app_id: &str,
        parent_window: &str,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, Results) {
        self.ask(server, Kind::Open, handle, parent_window, title, options)
            .await
    }

    async fn save_file(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        handle: ObjectPath<'_>,
        _app_id: &str,
        parent_window: &str,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, Results) {
        self.ask(server, Kind::Save, handle, parent_window, title, options)
            .await
    }

    async fn save_files(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        handle: ObjectPath<'_>,
        _app_id: &str,
        parent_window: &str,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, Results) {
        self.ask(
            server,
            Kind::SaveFiles,
            handle,
            parent_window,
            title,
            options,
        )
        .await
    }
}

pub fn setup(
    b: zbus::connection::Builder<'static>,
    tx: Waker,
    shared: std::sync::Arc<crate::shortcuts::Shared>,
) -> zbus::Result<zbus::connection::Builder<'static>> {
    b.name(NAME)?
        .serve_at(PATH, Chooser { tx: tx.clone() })?
        .serve_at(PATH, crate::shortcuts::Portal { shared, tx })
}
