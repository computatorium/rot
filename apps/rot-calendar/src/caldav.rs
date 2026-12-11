use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use rot_core::{ical, locale};
use rot_desktop::secrets;
use rot_sys::cancel::CancelToken;
use rot_sys::fsutil;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;
use rot_ui::Rgba;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::store::{self, ITEM_CAP};
use crate::xml::{self, Node};
const BATCH: usize = 30;
const STATE_FILE: &str = ".caldav.json";
const SERVICE: &str = "rot-calendar";
const NS: &str = "xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\" xmlns:a=\"http://apple.com/ns/ical/\"";

static COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub url: String,
    pub user: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Accounts {
    accounts: Vec<Account>,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted: usize,
    pub conflicts: usize,
    pub problems: Vec<String>,
}

impl Report {
    fn absorb(&mut self, o: Report) {
        self.uploaded += o.uploaded;
        self.downloaded += o.downloaded;
        self.deleted += o.deleted;
        self.conflicts += o.conflicts;
        self.problems.extend(o.problems);
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (n, what) in [
            (self.downloaded, "received"),
            (self.uploaded, "sent"),
            (self.deleted, "deleted"),
            (self.conflicts, "in conflict"),
        ] {
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        let head = if parts.is_empty() {
            "Calendars are up to date".to_owned()
        } else {
            format!("Synced: {}", parts.join(", "))
        };
        match self.problems.first() {
            None => format!("{head}."),
            Some(p) => format!("{head}; {} problems, first: {p}", self.problems.len()),
        }
    }
}

fn accounts_file() -> Result<PathBuf> {
    Ok(fsutil::xdg_data_home()?.join("rot/calendar-accounts.json"))
}

pub fn load_accounts() -> Vec<Account> {
    accounts_file()
        .ok()
        .and_then(|f| fsutil::read_bytes_capped(&f, 1 << 20).ok())
        .and_then(|b| serde_json::from_slice::<Accounts>(&b).ok())
        .map(|a| a.accounts)
        .unwrap_or_default()
}

fn save_accounts(accounts: &[Account]) -> Result<()> {
    let text = serde_json::to_vec_pretty(&Accounts {
        accounts: accounts.to_vec(),
    })?;
    fsutil::atomic_write(&accounts_file()?, &text, 0o600)
}

fn attrs(id: &str) -> [(&str, &str); 2] {
    [("service", SERVICE), ("account", id)]
}

fn store_password(account: &Account, password: &Secret) -> Result<()> {
    async_io::block_on(async {
        let c = secrets::Client::open().await?;
        c.delete(&attrs(&account.id)).await?;
        c.store(
            &format!("Calendar account {}", account.name),
            &attrs(&account.id),
            password,
        )
        .await?;
        Ok::<(), anyhow::Error>(())
    })
}

fn load_password(account: &Account) -> Result<Secret> {
    async_io::block_on(async {
        let c = secrets::Client::open().await?;
        c.lookup(&attrs(&account.id))
            .await?
            .with_context(|| format!("no password is stored for {}", account.name))
    })
}

fn forget_password(id: &str) -> Result<()> {
    async_io::block_on(async {
        let c = secrets::Client::open().await?;
        c.delete(&attrs(id)).await?;
        Ok::<(), anyhow::Error>(())
    })
}

struct Response {
    status: u16,
    etag: Option<String>,
    body: String,
}

struct Scratch {
    out: PathBuf,
    hdr: PathBuf,
    inp: PathBuf,
}

struct Http {
    user: String,
    password: Secret,
}

fn config_quote(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn work_dir() -> Result<PathBuf> {
    let dir = fsutil::xdg_cache_home()?.join("rot/calendar/http");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

fn header_etag(headers: &str) -> Option<String> {
    let mut found = None;
    for line in headers.lines() {
        if line.starts_with("HTTP/") {
            found = None;
        } else if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("etag")
        {
            found = Some(v.trim().to_owned());
        }
    }
    found
}

impl Http {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<Response> {
        let dir = work_dir()?;
        let stem = format!(
            "{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let tmp = Scratch {
            out: dir.join(format!("{stem}.out")),
            hdr: dir.join(format!("{stem}.hdr")),
            inp: dir.join(format!("{stem}.in")),
        };
        let result = self.run(method, url, headers, body, &tmp);
        for f in [&tmp.out, &tmp.hdr, &tmp.inp] {
            let _ = std::fs::remove_file(f);
        }
        result
    }

    fn run(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
        tmp: &Scratch,
    ) -> Result<Response> {
        let mut cmd = Cmd::tool("curl")?
            .args([
                "-sS",
                "-L",
                "--max-redirs",
                "5",
                "--max-time",
                "60",
                "--proto",
                scheme_of(url),
                "--proto-redir",
                scheme_of(url),
                "--max-filesize",
                &xml::MAX_BYTES.to_string(),
                "-A",
                "rot-calendar",
                "-X",
                method,
                "-H",
                "Expect:",
                "-w",
                "%{http_code}",
            ])
            .arg("-o")
            .arg(&tmp.out)
            .arg("-D")
            .arg(&tmp.hdr);
        for (k, v) in headers {
            cmd = cmd.arg("-H").arg(format!("{k}: {v}"));
        }
        if let Some(b) = body {
            fsutil::atomic_write(&tmp.inp, b.as_bytes(), 0o600)?;
            let mut arg = std::ffi::OsString::from("@");
            arg.push(&tmp.inp);
            cmd = cmd.arg("--data-binary").arg(arg);
        }
        if !self.user.is_empty() {
            let config = format!(
                "user = \"{}:{}\"\n",
                config_quote(&self.user),
                config_quote(self.password.expose())
            );
            cmd = cmd.args(["-K", "-"]).stdin_secret(Secret::new(config));
        }
        let done = cmd.arg(url).capture(&CancelToken::new())?;
        if !done.success() {
            bail!("{}", done.describe_failure("The server request"));
        }
        let status = done.stdout_str().trim().parse::<u16>().unwrap_or(0);
        let headers = fsutil::read_capped(&tmp.hdr, 1 << 20).unwrap_or_default();
        let body = fsutil::read_capped(&tmp.out, xml::MAX_BYTES).unwrap_or_default();
        Ok(Response {
            status,
            etag: header_etag(&headers),
            body,
        })
    }

    fn propfind(&self, url: &str, depth: &str, props: &str) -> Result<Vec<Found>> {
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><d:propfind {NS}><d:prop>{props}</d:prop></d:propfind>"
        );
        let r = self.request(
            "PROPFIND",
            url,
            &[
                ("Depth", depth),
                ("Content-Type", "application/xml; charset=utf-8"),
            ],
            Some(&body),
        )?;
        multistatus(url, &r)
    }

    fn report(&self, url: &str, body: &str) -> Result<Vec<Found>> {
        let r = self.request(
            "REPORT",
            url,
            &[
                ("Depth", "1"),
                ("Content-Type", "application/xml; charset=utf-8"),
            ],
            Some(body),
        )?;
        multistatus(url, &r)
    }
}

struct Found {
    href: String,
    props: Vec<Node>,
}

impl Found {
    fn prop(&self, name: &str) -> Option<&Node> {
        self.props.iter().find(|p| p.name == name)
    }

    fn text(&self, name: &str) -> Option<String> {
        self.prop(name)
            .map(|p| p.value().to_owned())
            .filter(|t| !t.is_empty())
    }

    fn inner_href(&self, name: &str) -> Option<String> {
        self.prop(name)
            .and_then(|p| p.find("href"))
            .map(|h| h.value().to_owned())
            .filter(|t| !t.is_empty())
    }
}

fn multistatus(url: &str, r: &Response) -> Result<Vec<Found>> {
    match r.status {
        200 | 207 => {}
        401 | 403 => bail!(
            "the server refused the user name or password ({})",
            r.status
        ),
        404 => bail!("the server has nothing at {url}"),
        s => bail!("the server answered {s} for {url}"),
    }
    let root = xml::parse(&r.body).context("the server sent an unreadable answer")?;
    if root.name != "multistatus" {
        bail!("the server did not answer with a WebDAV listing");
    }
    let mut out = Vec::new();
    for resp in root.children_named("response") {
        let href = resp
            .child("href")
            .map(|h| h.value().to_owned())
            .unwrap_or_default();
        let mut props = Vec::new();
        for ps in resp.children_named("propstat") {
            let ok = ps
                .child("status")
                .is_none_or(|s| s.value().contains(" 200"));
            if ok && let Some(p) = ps.child("prop") {
                props.extend(p.children.iter().cloned());
            }
        }
        out.push(Found { href, props });
    }
    Ok(out)
}

fn origin(url: &str) -> &str {
    let start = url.find("://").map_or(0, |i| i + 3);
    match url.get(start..).and_then(|r| r.find('/')) {
        Some(i) => url.get(..start + i).unwrap_or(url),
        None => url,
    }
}

fn scheme_of(url: &str) -> &'static str {
    if url.starts_with("https://") {
        "=https"
    } else {
        "=http"
    }
}

fn resolve(base: &str, href: &str) -> Result<String> {
    if href.starts_with("http://") || href.starts_with("https://") {
        if !origin(href).eq_ignore_ascii_case(origin(base)) {
            bail!("the server pointed to another address ({href}), which is not followed");
        }
        Ok(href.to_owned())
    } else if href.starts_with('/') {
        Ok(format!("{}{href}", origin(base)))
    } else {
        let dir = base.rsplit_once('/').map_or(base, |(d, _)| d);
        Ok(format!("{dir}/{href}"))
    }
}

fn path_of(href: &str) -> String {
    let rest = if href.starts_with("http://") || href.starts_with("https://") {
        let start = href.find("://").map_or(0, |i| i + 3);
        href.get(start..)
            .and_then(|r| r.find('/').and_then(|i| r.get(i..)))
            .unwrap_or("/")
    } else {
        href
    };
    rest.to_owned()
}

fn same_path(a: &str, b: &str) -> bool {
    path_of(a).trim_end_matches('/') == path_of(b).trim_end_matches('/')
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        if c == b'%'
            && let Some(h) = s.get(i + 1..i + 3)
            && let Ok(v) = u8::from_str_radix(h, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn file_name_of(href: &str) -> String {
    const NAME_CAP: usize = 200;
    let path = path_of(href);
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let raw = percent_decode(last);
    let raw = raw.strip_suffix(b".ics").unwrap_or(&raw);
    if raw.is_empty() {
        return format!("{}.ics", crate::model::new_uid());
    }
    let mut stem = String::new();
    for (i, &b) in raw.iter().enumerate() {
        let plain =
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'@') || (b == b'.' && i > 0);
        if plain {
            stem.push(char::from(b));
        } else {
            stem.push_str(&format!("%{b:02X}"));
        }
    }
    if stem.len() > NAME_CAP {
        let hash = digest(&path);
        return format!("h-{}.ics", hash.get(..32).unwrap_or(&hash));
    }
    format!("{stem}.ics")
}

fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Clone, Debug)]
struct Remote {
    url: String,
    name: String,
    color: Option<String>,
}

fn discover(http: &Http, start: &str) -> Result<Vec<Remote>> {
    const PRINCIPAL: &str = "<d:current-user-principal/><c:calendar-home-set/><d:resourcetype/><d:displayname/><a:calendar-color/>";
    let mut first = http.propfind(start, "0", PRINCIPAL);
    if first.is_err() {
        let well_known = format!("{}/.well-known/caldav", origin(start));
        if let Ok(r) = http.propfind(&well_known, "0", PRINCIPAL) {
            first = Ok(r);
        }
    }
    let found = first?;
    let Some(top) = found.first() else {
        bail!("the server listed nothing at {start}");
    };
    if top
        .prop("resourcetype")
        .is_some_and(|r| r.find("calendar").is_some())
    {
        return Ok(vec![Remote {
            url: start.to_owned(),
            name: top.text("displayname").unwrap_or_default(),
            color: top.text("calendar-color"),
        }]);
    }
    let home = match top.inner_href("calendar-home-set") {
        Some(h) => resolve(start, &h)?,
        None => {
            let principal = top
                .inner_href("current-user-principal")
                .context("the server does not say where the calendars are")?;
            let principal = resolve(start, &principal)?;
            let p = http.propfind(&principal, "0", "<c:calendar-home-set/>")?;
            let h = p
                .first()
                .and_then(|f| f.inner_href("calendar-home-set"))
                .context("the server has no calendar home for this user")?;
            resolve(&principal, &h)?
        }
    };
    let listing = http.propfind(
        &home,
        "1",
        "<d:resourcetype/><d:displayname/><a:calendar-color/><c:supported-calendar-component-set/>",
    )?;
    let mut out = Vec::new();
    for f in listing {
        let is_calendar = f
            .prop("resourcetype")
            .is_some_and(|r| r.find("calendar").is_some());
        if is_calendar {
            out.push(Remote {
                url: resolve(&home, &f.href)?,
                name: f.text("displayname").unwrap_or_default(),
                color: f.text("calendar-color"),
            });
        }
    }
    if out.is_empty() {
        bail!("the server has no calendars for this user");
    }
    Ok(out)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Tracked {
    href: String,
    etag: String,
    hash: String,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    account: String,
    url: String,
    items: BTreeMap<String, Tracked>,
}

fn read_state(dir: &Path) -> Option<State> {
    let b = fsutil::read_bytes_capped(&dir.join(STATE_FILE), 32 << 20).ok()?;
    serde_json::from_slice(&b).ok()
}

fn write_state(dir: &Path, state: &State) -> Result<()> {
    let b = serde_json::to_vec(state)?;
    fsutil::atomic_write(&dir.join(STATE_FILE), &b, 0o600)
}

fn local_dirs() -> Vec<PathBuf> {
    store::root()
        .ok()
        .and_then(|r| std::fs::read_dir(r).ok())
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

fn find_local(account: &str, url: &str) -> Option<PathBuf> {
    local_dirs()
        .into_iter()
        .find(|d| read_state(d).is_some_and(|s| s.account == account && same_path(&s.url, url)))
}

fn parse_color(text: &str) -> Option<Rgba> {
    let t = text.trim();
    let t = if t.len() == 9 { t.get(..7)? } else { t };
    Rgba::parse(t).ok()
}

fn local_calendar(account: &Account, remote: &Remote, accent: Rgba) -> Result<PathBuf> {
    if let Some(d) = find_local(&account.id, &remote.url) {
        return Ok(d);
    }
    let display = if remote.name.is_empty() {
        file_name_of(&remote.url)
            .trim_end_matches(".ics")
            .to_owned()
    } else {
        remote.name.clone()
    };
    let color = remote
        .color
        .as_deref()
        .and_then(parse_color)
        .unwrap_or(accent);
    let cal = store::create(
        &store::root()?,
        &format!("{} \u{2013} {display}", account.name),
        color,
    )?;
    write_state(
        &cal.dir,
        &State {
            account: account.id.clone(),
            url: remote.url.clone(),
            items: BTreeMap::new(),
        },
    )?;
    Ok(cal.dir)
}

fn list_remote(http: &Http, url: &str) -> Result<BTreeMap<String, String>> {
    let found = http.propfind(url, "1", "<d:getetag/><d:resourcetype/>")?;
    let mut out = BTreeMap::new();
    for f in found {
        if same_path(&f.href, url) {
            continue;
        }
        let collection = f
            .prop("resourcetype")
            .is_some_and(|r| !r.children.is_empty());
        if collection {
            continue;
        }
        if let Some(etag) = f.text("getetag") {
            out.insert(path_of(&f.href), etag);
        }
    }
    Ok(out)
}

fn fetch(http: &Http, url: &str, hrefs: &[String]) -> Result<Vec<(String, String, String)>> {
    let mut out = Vec::new();
    for chunk in hrefs.chunks(BATCH) {
        let list: String = chunk
            .iter()
            .map(|h| format!("<d:href>{}</d:href>", xml::escape(h)))
            .collect();
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><c:calendar-multiget {NS}><d:prop><d:getetag/><c:calendar-data/></d:prop>{list}</c:calendar-multiget>"
        );
        for f in http.report(url, &body)? {
            if let (Some(etag), Some(data)) = (f.text("getetag"), f.prop("calendar-data")) {
                let text = data.text.trim_start().to_owned();
                if !text.is_empty() {
                    out.push((path_of(&f.href), etag, text));
                }
            }
        }
    }
    Ok(out)
}

fn stamp(text: &str) -> Option<i64> {
    let calendars = ical::parse(text).ok()?;
    let floating = locale::system_zone();
    let floating = &floating;
    calendars
        .iter()
        .flat_map(|cal| {
            cal.children.iter().filter_map(move |c| {
                let p = c.get("LAST-MODIFIED").or_else(|| c.get("DTSTAMP"))?;
                let at = ical::When::parse(p)?.zoned(Some(cal), floating)?;
                Some(at.timestamp().as_second())
            })
        })
        .max()
}

fn local_files(dir: &Path) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.filter_map(Result::ok) {
        let p = e.path();
        let is_ics = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ics"));
        if !is_ics {
            continue;
        }
        let (Some(name), Ok(text)) = (
            p.file_name().map(|n| n.to_string_lossy().into_owned()),
            fsutil::read_capped(&p, ITEM_CAP),
        ) else {
            continue;
        };
        let hash = digest(&text);
        out.insert(name, (text, hash));
    }
    out
}

fn conflict_copy(text: &str) -> Option<(String, String)> {
    let mut calendars = ical::parse(text).ok()?;
    let uid = crate::model::new_uid();
    for child in calendars.iter_mut().flat_map(|c| c.children.iter_mut()) {
        if child.get("UID").is_some() {
            child.set(ical::Prop::new("UID", uid.clone()));
        }
    }
    let body: String = calendars.iter().map(ical::Component::write).collect();
    Some((uid, body))
}

fn ok_status(s: u16) -> bool {
    matches!(s, 200 | 201 | 204)
}

fn upload(http: &Http, url: &str, text: &str, guard: (&str, &str)) -> Result<Response> {
    http.request(
        "PUT",
        url,
        &[
            ("Content-Type", "text/calendar; charset=utf-8"),
            (guard.0, guard.1),
        ],
        Some(text),
    )
}

fn sync_collection(http: &Http, dir: &Path, url: &str, state: &mut State) -> Result<Report> {
    let mut report = Report::default();
    let remote = list_remote(http, url)?;
    let mut local = local_files(dir);
    let mut to_fetch: Vec<String> = Vec::new();
    let mut to_send: Vec<(String, Option<String>)> = Vec::new();

    let names: Vec<String> = state.items.keys().cloned().collect();
    for name in names {
        let Some(t) = state.items.get(&name).cloned() else {
            continue;
        };
        let rem = remote.get(&t.href);
        match (local.get(&name), rem) {
            (None, None) => {
                state.items.remove(&name);
            }
            (None, Some(e)) => {
                if *e == t.etag {
                    let sent = resolve(url, &t.href).and_then(|target| {
                        http.request("DELETE", &target, &[("If-Match", &t.etag)], None)
                    });
                    let r = match sent {
                        Ok(r) => r,
                        Err(e) => {
                            report.problems.push(format!("{name}: {e:#}"));
                            continue;
                        }
                    };
                    if ok_status(r.status) || r.status == 404 {
                        report.deleted += 1;
                        state.items.remove(&name);
                    } else {
                        report.problems.push(format!(
                            "{name}: the server answered {} to a delete",
                            r.status
                        ));
                    }
                } else {
                    to_fetch.push(t.href.clone());
                    state.items.remove(&name);
                }
            }
            (Some((_, h)), None) => {
                if *h == t.hash {
                    let _ = std::fs::remove_file(dir.join(&name));
                    local.remove(&name);
                    report.deleted += 1;
                }
                state.items.remove(&name);
            }
            (Some((_, h)), Some(e)) => match (*h != t.hash, *e != t.etag) {
                (false, false) => {}
                (true, false) => to_send.push((name.clone(), Some(t.etag.clone()))),
                (false, true) => to_fetch.push(t.href.clone()),
                (true, true) => to_fetch.push(t.href.clone()),
            },
        }
    }

    let tracked: HashSet<String> = state.items.values().map(|t| t.href.clone()).collect();
    for href in remote.keys() {
        if tracked.contains(href) || to_fetch.contains(href) {
            continue;
        }
        to_fetch.push(href.clone());
    }

    for (href, etag, text) in fetch(http, url, &to_fetch)? {
        if text.len() as u64 > ITEM_CAP {
            report.problems.push(format!(
                "{href}: the event is larger than {} MiB and was skipped",
                ITEM_CAP >> 20
            ));
            continue;
        }
        let existing = state
            .items
            .iter()
            .find(|(_, t)| t.href == href)
            .map(|(n, _)| n.clone());
        let name = existing.unwrap_or_else(|| file_name_of(&href));
        if state.items.get(&name).is_some_and(|t| t.href != href) {
            report.problems.push(format!(
                "{name}: two events on the server map to the same file, {href} was skipped"
            ));
            continue;
        }
        let tracked_hash = state.items.get(&name).map(|t| t.hash.clone());
        let disk = fsutil::read_capped(&dir.join(&name), ITEM_CAP).ok();
        if let Some(mine) = disk {
            let mine_hash = digest(&mine);
            let dirty = mine_hash != digest(&text) && tracked_hash.as_deref() != Some(&mine_hash);
            if dirty {
                report.conflicts += 1;
                if stamp(&mine) > stamp(&text) {
                    local.insert(name.clone(), (mine, mine_hash));
                    state.items.insert(
                        name.clone(),
                        Tracked {
                            href,
                            etag: etag.clone(),
                            hash: tracked_hash.unwrap_or_default(),
                        },
                    );
                    to_send.push((name, Some(etag)));
                    continue;
                }
                let Some(copy) = conflict_copy(&mine) else {
                    report
                        .problems
                        .push(format!("{name}: kept the local copy, it cannot be merged"));
                    continue;
                };
                let copy_name = file_name_of(&copy.0);
                if let Err(e) =
                    fsutil::atomic_write(&dir.join(&copy_name), copy.1.as_bytes(), 0o644)
                {
                    report.problems.push(format!("{copy_name}: {e:#}"));
                    continue;
                }
                let hash = digest(&copy.1);
                local.insert(copy_name, (copy.1, hash));
            }
        }
        if ical::parse(&text).is_err() {
            report
                .problems
                .push(format!("{name}: the server sent an unreadable event"));
            continue;
        }
        if let Err(e) = fsutil::atomic_write(&dir.join(&name), text.as_bytes(), 0o644) {
            report.problems.push(format!("{name}: {e:#}"));
            continue;
        }
        state.items.insert(
            name.clone(),
            Tracked {
                href,
                etag,
                hash: digest(&text),
            },
        );
        local.insert(name, (text.clone(), digest(&text)));
        report.downloaded += 1;
    }

    let fresh: Vec<String> = local
        .keys()
        .filter(|n| !state.items.contains_key(*n) && !to_send.iter().any(|(s, _)| s == *n))
        .cloned()
        .collect();
    for name in fresh {
        to_send.push((name, None));
    }

    let mut unknown_etag = false;
    for (name, etag) in to_send {
        let Some((text, hash)) = local.get(&name).cloned() else {
            continue;
        };
        if ical::parse(&text).is_err() {
            report
                .problems
                .push(format!("{name}: not sent, it is not valid iCalendar"));
            continue;
        }
        let (target, href, guard) = match (&etag, state.items.get(&name)) {
            (Some(e), Some(t)) => match resolve(url, &t.href) {
                Ok(target) => (target, t.href.clone(), ("If-Match", e.clone())),
                Err(e) => {
                    report.problems.push(format!("{name}: {e:#}"));
                    continue;
                }
            },
            _ => {
                let target = format!("{}/{name}", url.trim_end_matches('/'));
                (
                    target.clone(),
                    path_of(&target),
                    ("If-None-Match", "*".to_owned()),
                )
            }
        };
        let r = match upload(http, &target, &text, (guard.0, &guard.1)) {
            Ok(r) => r,
            Err(e) => {
                report.problems.push(format!("{name}: {e:#}"));
                continue;
            }
        };
        if ok_status(r.status) {
            if r.etag.is_none() {
                unknown_etag = true;
            }
            state.items.insert(
                name,
                Tracked {
                    href,
                    etag: r.etag.unwrap_or_default(),
                    hash,
                },
            );
            report.uploaded += 1;
        } else if r.status == 412 {
            report.conflicts += 1;
        } else {
            report.problems.push(format!(
                "{name}: the server answered {} to an upload",
                r.status
            ));
        }
    }
    if unknown_etag {
        let now = list_remote(http, url)?;
        for t in state.items.values_mut() {
            if t.etag.is_empty()
                && let Some(e) = now.get(&t.href)
            {
                t.etag.clone_from(e);
            }
        }
    }
    Ok(report)
}

pub fn fetch_feed(address: &str) -> Result<PathBuf> {
    let url = address
        .strip_prefix("webcals://")
        .or_else(|| address.strip_prefix("webcal://"))
        .map_or_else(|| address.to_string(), |rest| format!("https://{rest}"));
    require_secure(&url)?;
    let http = Http {
        user: String::new(),
        password: Secret::new(String::new()),
    };
    let response = http.request("GET", &url, &[("Accept", "text/calendar")], None)?;
    if !ok_status(response.status) {
        bail!("the server answered {}", response.status);
    }
    let file = work_dir()?.join(format!("feed-{}.ics", &digest(&url)[..16]));
    fsutil::atomic_write(&file, response.body.as_bytes(), 0o600)?;
    Ok(file)
}

fn client(account: &Account) -> Result<Http> {
    require_secure(&account.url)?;
    Ok(Http {
        user: account.user.clone(),
        password: load_password(account)?,
    })
}

fn sync_account(account: &Account, accent: Rgba) -> Result<Report> {
    let http = client(account)?;
    let mut report = Report::default();
    for remote in discover(&http, &account.url)? {
        let label = if remote.name.is_empty() {
            remote.url.clone()
        } else {
            remote.name.clone()
        };
        let one = (|| -> Result<Report> {
            let dir = local_calendar(account, &remote, accent)?;
            let mut state = read_state(&dir).unwrap_or(State {
                account: account.id.clone(),
                url: remote.url.clone(),
                items: BTreeMap::new(),
            });
            let result = sync_collection(&http, &dir, &remote.url, &mut state);
            write_state(&dir, &state)?;
            result
        })();
        match one {
            Ok(r) => report.absorb(r),
            Err(e) => report
                .problems
                .push(format!("{} / {label}: {e:#}", account.name)),
        }
    }
    Ok(report)
}

pub fn sync_all(accounts: &[Account], accent: Rgba) -> Report {
    let mut report = Report::default();
    for a in accounts {
        match sync_account(a, accent) {
            Ok(r) => report.absorb(r),
            Err(e) => report.problems.push(format!("{}: {e:#}", a.name)),
        }
    }
    report
}

fn loopback(url: &str) -> bool {
    let Some(authority) = url
        .strip_prefix("http://")
        .and_then(|r| r.split('/').next())
    else {
        return false;
    };
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or("", |(h, _)| h),
        None => authority.split(':').next().unwrap_or(""),
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

fn require_secure(url: &str) -> Result<()> {
    if url.starts_with("https://") || loopback(url) {
        Ok(())
    } else {
        bail!("the server address must start with https:// unless it is on this computer")
    }
}

pub fn add_account(
    name: &str,
    url: &str,
    user: &str,
    password: Secret,
    accent: Rgba,
) -> Result<Report> {
    let url = url.trim();
    require_secure(url)?;
    if name.trim().is_empty() || user.trim().is_empty() {
        bail!("an account needs a name and a user name");
    }
    let mut accounts = load_accounts();
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let base = base.trim_matches('-').to_owned();
    let base = if base.is_empty() {
        "account".to_owned()
    } else {
        base
    };
    let mut id = base.clone();
    let mut n = 2;
    while accounts.iter().any(|a| a.id == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    let account = Account {
        id,
        name: name.trim().to_owned(),
        url: url.to_owned(),
        user: user.trim().to_owned(),
    };
    store_password(&account, &password)?;
    let probe = Http {
        user: account.user.clone(),
        password,
    };
    if let Err(e) = discover(&probe, &account.url) {
        let _ = forget_password(&account.id);
        return Err(e);
    }
    accounts.push(account.clone());
    save_accounts(&accounts)?;
    Ok(sync_all(std::slice::from_ref(&account), accent))
}

pub fn remove_account(id: &str) -> Result<()> {
    for d in local_dirs() {
        if read_state(&d).is_some_and(|s| s.account == id) {
            std::fs::remove_dir_all(&d).with_context(|| format!("removing {}", d.display()))?;
        }
    }
    let _ = forget_password(id);
    let rest: Vec<Account> = load_accounts().into_iter().filter(|a| a.id != id).collect();
    save_accounts(&rest)
}
