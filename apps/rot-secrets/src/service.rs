use std::collections::BTreeMap;
use std::sync::mpsc;
use std::thread;

use futures_lite::StreamExt;
use rot_desktop::abus;
use rot_desktop::secrets::{self, Client, CollectionInfo, ItemInfo, ItemUpdate, SecretsError};
use rot_sys::secret::Secret;
use rot_ui::Waker;

pub struct Snapshot {
    pub collections: Vec<CollectionInfo>,
    pub items: Vec<(String, Vec<ItemInfo>)>,
}

pub struct NewItem {
    pub collection: String,
    pub label: String,
    pub attributes: BTreeMap<String, String>,
    pub secret: Secret,
}

pub enum Req {
    Refresh,
    Secret(String),
    Unlock(Vec<String>),
    Lock(Vec<String>),
    CreateCollection(String),
    DeleteCollection(String),
    Rename(String, String),
    SetDefault(String),
    Create(NewItem),
    Update(String, ItemUpdate),
    Delete(Vec<String>),
    Import(Vec<NewItem>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Unlock,
    Lock,
    CreateKeyring,
    DeleteKeyring,
    Rename,
    Default,
    CreateItem,
    Save,
    Delete,
    Import,
}

pub struct Done {
    pub created: Option<String>,
    pub count: usize,
}

pub enum Msg {
    Snapshot(Result<Snapshot, SecretsError>),
    Secret(String, Result<Secret, SecretsError>),
    Done(Op, Result<Done, SecretsError>),
    Changed,
}

pub struct Service {
    tx: mpsc::Sender<Req>,
}

impl Service {
    pub fn start(waker: Waker) -> Result<Service, String> {
        let (tx, rx) = mpsc::channel();
        let w = waker.clone();
        thread::Builder::new()
            .name("secrets-bus".into())
            .spawn(move || worker(&rx, &w))
            .map_err(|e| format!("cannot start the Secret Service worker: {e}"))?;
        thread::Builder::new()
            .name("secrets-watch".into())
            .spawn(move || watch(waker))
            .map_err(|e| format!("cannot start the Secret Service watcher: {e}"))?;
        Ok(Service { tx })
    }

    pub fn send(&self, req: Req) -> bool {
        self.tx.send(req).is_ok()
    }
}

fn watch(waker: Waker) {
    async_io::block_on(abus::supervise_bus(
        "rot-secrets",
        "Secret Service",
        false,
        Ok,
        |_| true,
        move |conn| {
            let waker = waker.clone();
            async move {
                let mut events = secrets::change_events(&conn)
                    .await
                    .map_err(|e| e.to_string())?;
                while events.next().await.is_some() {
                    if !waker.send_latest("secrets-changed", Msg::Changed) {
                        return Ok(());
                    }
                }
                Err("the Secret Service signal stream ended".to_string())
            }
        },
    ));
}

fn worker(rx: &mpsc::Receiver<Req>, waker: &Waker) {
    let mut client: Option<Client> = None;
    for req in rx {
        let msg = async_io::block_on(handle(&mut client, req));
        if !waker.send(msg) {
            return;
        }
    }
}

fn op_of(req: &Req) -> Option<Op> {
    Some(match req {
        Req::Unlock(_) => Op::Unlock,
        Req::Lock(_) => Op::Lock,
        Req::CreateCollection(_) => Op::CreateKeyring,
        Req::DeleteCollection(_) => Op::DeleteKeyring,
        Req::Rename(..) => Op::Rename,
        Req::SetDefault(_) => Op::Default,
        Req::Create(_) => Op::CreateItem,
        Req::Update(..) => Op::Save,
        Req::Delete(_) => Op::Delete,
        Req::Import(_) => Op::Import,
        Req::Refresh | Req::Secret(_) => return None,
    })
}

fn failed(req: &Req, e: SecretsError) -> Msg {
    match (req, op_of(req)) {
        (Req::Secret(p), _) => Msg::Secret(p.clone(), Err(e)),
        (_, Some(op)) => Msg::Done(op, Err(e)),
        _ => Msg::Snapshot(Err(e)),
    }
}

fn borrowed(paths: &[String]) -> Vec<&str> {
    paths.iter().map(String::as_str).collect()
}

fn pairs(attrs: &BTreeMap<String, String>) -> Vec<(&str, &str)> {
    attrs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect()
}

async fn snapshot(c: &Client) -> Result<Snapshot, SecretsError> {
    let collections = c.collections().await?;
    let mut items = Vec::new();
    for col in collections.iter().filter(|c| !c.locked) {
        items.push((col.path.clone(), c.items(&col.path).await?));
    }
    Ok(Snapshot { collections, items })
}

async fn run(c: &Client, req: &Req) -> Msg {
    let done = |op, r: Result<Done, SecretsError>| Msg::Done(op, r);
    let nothing = |r: Result<(), SecretsError>| {
        r.map(|()| Done {
            created: None,
            count: 0,
        })
    };
    match req {
        Req::Refresh => Msg::Snapshot(snapshot(c).await),
        Req::Secret(p) => Msg::Secret(p.clone(), c.item_secret(p).await),
        Req::Unlock(p) => done(Op::Unlock, nothing(c.unlock(&borrowed(p)).await)),
        Req::Lock(p) => done(Op::Lock, nothing(c.lock(&borrowed(p)).await)),
        Req::CreateCollection(label) => done(
            Op::CreateKeyring,
            c.create_collection(label).await.map(|p| Done {
                created: Some(p),
                count: 1,
            }),
        ),
        Req::DeleteCollection(p) => done(Op::DeleteKeyring, nothing(c.delete_collection(p).await)),
        Req::Rename(p, label) => done(Op::Rename, nothing(c.rename_collection(p, label).await)),
        Req::SetDefault(p) => done(Op::Default, nothing(c.set_default(p).await)),
        Req::Create(n) => done(
            Op::CreateItem,
            c.create_item(
                &n.collection,
                &n.label,
                &pairs(&n.attributes),
                &n.secret,
                false,
            )
            .await
            .map(|p| Done {
                created: Some(p),
                count: 1,
            }),
        ),
        Req::Update(p, u) => done(Op::Save, nothing(c.update_item(p, u).await)),
        Req::Delete(paths) => {
            let mut result = Ok(());
            for p in paths {
                result = c.delete_item(p).await;
                if result.is_err() {
                    break;
                }
            }
            done(Op::Delete, nothing(result))
        }
        Req::Import(items) => {
            let mut count = 0;
            let mut result = Ok(());
            for n in items {
                result = c
                    .create_item(
                        &n.collection,
                        &n.label,
                        &pairs(&n.attributes),
                        &n.secret,
                        false,
                    )
                    .await
                    .map(|_| ());
                if result.is_err() {
                    break;
                }
                count += 1;
            }
            done(
                Op::Import,
                result.map(|()| Done {
                    created: None,
                    count,
                }),
            )
        }
    }
}

async fn handle(client: &mut Option<Client>, req: Req) -> Msg {
    if client.is_none() {
        match Client::open().await {
            Ok(c) => *client = Some(c),
            Err(e) => return failed(&req, e),
        }
    }
    let Some(c) = client.as_ref() else {
        return failed(&req, SecretsError::NoProvider);
    };
    let msg = run(c, &req).await;
    let broken = match &msg {
        Msg::Snapshot(Err(e)) | Msg::Secret(_, Err(e)) | Msg::Done(_, Err(e)) => {
            matches!(e, SecretsError::NoProvider | SecretsError::Bus(_))
        }
        _ => false,
    };
    if broken {
        *client = None;
    }
    msg
}
