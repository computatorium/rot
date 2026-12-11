use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use serde_json::Value;

use super::{
    Distro, FOREIGN_DIR, Op, REPOS_KEY, container_exists, container_name, current_user,
    find_distro, load_declared, not_read, read_declared, refuse_sudo, require_distros,
    require_user, run_sync_tool, sync_after_switch, valid_distro_id,
};
use crate::common::tools;
use crate::manage::Ctx;
use crate::manage::build::Mode;
use crate::manage::settings::{self, After, Document};
use crate::manage::util::{Cancelled, note, take_lock, usage, warn};

/// Repository entries by distribution, as written in rot.json: a string
/// (`ppa:…`, `copr:…`, `obs:…`) or an object.
pub type RepoLists = BTreeMap<String, Vec<Value>>;

const REPO_FIELDS: [&str; 9] = [
    "name",
    "ppa",
    "copr",
    "obs",
    "url",
    "key",
    "fingerprint",
    "suites",
    "components",
];
const SHORTHANDS: [&str; 3] = ["ppa", "copr", "obs"];

/// What identifies one repository entry.
#[derive(Debug, PartialEq, Eq)]
struct RepoId {
    kind: String,
    /// `<owner>/<name>` and the like, or the address for `url`.
    source: String,
    name: String,
}

impl RepoId {
    fn label(&self) -> String {
        if self.kind == "url" {
            self.source.clone()
        } else {
            format!("{}:{}", self.kind, self.source)
        }
    }

    fn is(&self, arg: &str) -> bool {
        self.name == arg || self.label() == arg
    }
}

fn word(extra: &[u8]) -> impl Fn(u8) -> bool + '_ {
    move |b| b.is_ascii_alphanumeric() || extra.contains(&b)
}

fn all_bytes(s: &str, ok: impl Fn(u8) -> bool) -> bool {
    !s.is_empty() && s.bytes().all(ok)
}

/// The group module's patterns for `ppa`, `copr` and `obs` sources.
fn valid_source(kind: &str, source: &str) -> bool {
    let Some((owner, rest)) = source.split_once('/') else {
        return false;
    };
    match kind {
        "ppa" => [owner, rest].iter().all(|p| {
            p.bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".+-".contains(&b))
        }),
        "copr" => {
            all_bytes(owner.strip_prefix('@').unwrap_or(owner), word(b"_.-"))
                && all_bytes(rest, word(b"_.+-"))
        }
        "obs" => {
            owner.split(':').all(|p| all_bytes(p, word(b"_.+-"))) && all_bytes(rest, word(b"_.+-"))
        }
        _ => false,
    }
}

fn source_example(kind: &str) -> &'static str {
    match kind {
        "ppa" => "ppa:deadsnakes/ppa",
        "copr" => "copr:atim/starship",
        _ => "obs:home:user:project/openSUSE_Tumbleweed",
    }
}

fn valid_repo_name(name: &str) -> bool {
    name.len() <= 64
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && name.bytes().all(word(b"._+-"))
}

/// Spaces dropped and upper case, as the group module stores it.
fn normalise_fingerprint(f: &str) -> String {
    f.replace(' ', "").to_ascii_uppercase()
}

fn valid_fingerprint(f: &str) -> bool {
    matches!(f.len(), 40 | 64) && f.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The name the group module gives a shorthand repository.
fn default_repo_name(kind: &str, source: &str) -> String {
    let (owner, rest) = source.split_once('/').unwrap_or((source, ""));
    match kind {
        "ppa" => format!("ppa-{owner}-{rest}"),
        "copr" => format!("copr-{}-{rest}", owner.replace('@', "group-")),
        _ => format!("obs-{}", source.replace([':', '/'], "-")),
    }
}

/// Check the shape of one entry (the same rules as the group module,
/// except those that depend on the distribution; see [`check_repo_for`]).
fn parse_repo(v: &Value) -> Result<RepoId> {
    let shorthand = |s: &str| -> Result<RepoId> {
        let (kind, source) = s
            .split_once(':')
            .filter(|(k, _)| SHORTHANDS.contains(k))
            .ok_or_else(|| {
                anyhow!(
                    "{s:?}: a repository written as a string starts with ppa:, copr: or obs:; \
                     describe other repositories with url, key, fingerprint and name"
                )
            })?;
        if !valid_source(kind, source) {
            bail!(
                "{s:?}: {kind} repositories are written {}",
                source_example(kind)
            );
        }
        Ok(RepoId {
            kind: kind.to_string(),
            source: source.to_string(),
            name: default_repo_name(kind, source),
        })
    };
    let obj = match v {
        Value::String(s) => return shorthand(s),
        Value::Object(o) => o,
        _ => bail!("every repository is a string such as \"ppa:owner/name\" or an object"),
    };
    if let Some(k) = obj.keys().find(|k| !REPO_FIELDS.contains(&k.as_str())) {
        bail!(
            "unknown field {k:?} in a repository (fields: {})",
            REPO_FIELDS.join(", ")
        );
    }
    let text = |k: &str| -> Result<Option<&str>> {
        match obj.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.as_str())),
            Some(_) => bail!("{k} must be a string"),
        }
    };
    let words = |k: &str, ok: &dyn Fn(u8) -> bool| -> Result<usize> {
        match obj.get(k) {
            None | Some(Value::Null) => Ok(0),
            Some(Value::Array(a)) => {
                for x in a {
                    if !x.as_str().is_some_and(|s| all_bytes(s, ok)) {
                        bail!("{k} must be a list of plain words");
                    }
                }
                Ok(a.len())
            }
            Some(_) => bail!("{k} must be a list of plain words"),
        }
    };
    let kinds: Vec<&str> = SHORTHANDS
        .iter()
        .chain(&["url"])
        .copied()
        .filter(|k| obj.get(*k).is_some_and(|v| !v.is_null()))
        .collect();
    let [kind] = kinds[..] else {
        bail!("a repository sets exactly one of ppa, copr, obs and url");
    };
    let source = text(kind)?.unwrap_or_default();
    let name = text("name")?;
    if let Some(n) = name
        && !valid_repo_name(n)
    {
        bail!(
            "name {n:?}: letters, digits and . _ + - only (64 at most), starting with a letter \
             or digit"
        );
    }
    let fingerprint = text("fingerprint")?.map(normalise_fingerprint);
    if let Some(f) = &fingerprint
        && !valid_fingerprint(f)
    {
        bail!("fingerprint must be the full 40 (or 64) hexadecimal digits of the key");
    }
    let key = text("key")?;
    let extras = words("suites", &word(b"{}._/-"))? + words("components", &word(b"._-"))?;
    if kind != "url" {
        let id = shorthand(&format!("{kind}:{source}"))?;
        if key.is_some() || extras > 0 {
            bail!(
                "{}: key, suites and components are only for url repositories",
                id.label()
            );
        }
        return Ok(RepoId {
            name: name.map_or(id.name, str::to_string),
            ..id
        });
    }
    if !(source.starts_with("https://") || source.starts_with("http://"))
        || source.contains(char::is_whitespace)
    {
        bail!("url {source:?} must be an http(s) address");
    }
    if !key.is_some_and(|k| k.starts_with("https://") && !k.contains(char::is_whitespace)) {
        bail!("{source}: key must be the https address of the repository's signing key");
    }
    if fingerprint.is_none() {
        bail!("{source}: fingerprint (of the signing key) is required for url repositories");
    }
    let name = name.ok_or_else(|| anyhow!("{source}: name is required for url repositories"))?;
    Ok(RepoId {
        kind: kind.to_string(),
        source: source.to_string(),
        name: name.to_string(),
    })
}

/// The rules that depend on the distribution: the kinds it accepts, and
/// suites for apt.
fn check_repo_for(d: &Distro, v: &Value) -> Result<RepoId> {
    let id = parse_repo(v)?;
    if !d.repo_kinds.contains(&id.kind) {
        if d.repo_kinds.is_empty() {
            bail!(
                "{} takes packages from its official repositories only",
                d.name
            );
        }
        let home = match id.kind.as_str() {
            "ppa" => "PPAs are for Ubuntu; ",
            "copr" => "COPRs are for Fedora; ",
            "obs" => "OBS repositories are for openSUSE; ",
            _ => "",
        };
        bail!(
            "{}: {home}{} takes: {}",
            id.label(),
            d.name,
            d.repo_kinds.join(", ")
        );
    }
    let has = |k: &str| v.get(k).is_some_and(|x| !x.is_null());
    if id.kind == "url" {
        if d.repo_format.as_deref() == Some("deb822") {
            if !has("suites") || v["suites"].as_array().is_some_and(Vec::is_empty) {
                bail!(
                    "{}: give the suite, e.g. --suite stable or --suite '{{codename}}'",
                    id.label()
                );
            }
        } else if has("suites") || has("components") {
            bail!(
                "{}: suites and components are only for Debian and Ubuntu repositories",
                id.label()
            );
        }
    }
    Ok(id)
}

/// The `foreign.repos` entries of rot.json, checked for shape.
pub fn foreign_repos(doc: &Document) -> Result<RepoLists> {
    let shape = || {
        anyhow!(
            "must be a JSON object of repository lists, e.g. \
             {{ \"ubuntu\": [\"ppa:deadsnakes/ppa\"] }}"
        )
    };
    let mut out = RepoLists::new();
    let Some(v) = doc.get(&REPOS_KEY) else {
        return Ok(out);
    };
    let Value::Object(map) = v else {
        return Err(shape());
    };
    for (distro, items) in map {
        if !valid_distro_id(distro) {
            bail!("invalid distribution id {distro:?}");
        }
        let Value::Array(items) = items else {
            return Err(shape());
        };
        let mut names = BTreeMap::new();
        for item in items {
            let id = parse_repo(item).map_err(|e| anyhow!("{distro}: {e:#}"))?;
            if let Some(other) = names.insert(id.name.clone(), item)
                && other != item
            {
                bail!(
                    "{distro}: two different repositories are named {}; give one another name",
                    id.name
                );
            }
        }
        out.insert(distro.clone(), items.clone());
    }
    Ok(out)
}

/// Store the repositories as `foreign.repos`, without empty lists.
fn set_foreign_repos(doc: &mut Document, lists: &RepoLists) {
    let tidy: serde_json::Map<String, Value> = lists
        .iter()
        .filter(|(_, l)| !l.is_empty())
        .map(|(d, l)| (d.clone(), Value::Array(l.clone())))
        .collect();
    if tidy.is_empty() {
        doc.remove(&REPOS_KEY);
    } else {
        doc.set(&REPOS_KEY, Value::Object(tidy));
    }
}

/// The rot.json entry for `rot pkg repo add`: the shorthand string when
/// nothing else is given, else an object.
pub(super) fn repo_entry(
    source: &str,
    name: Option<String>,
    key: Option<String>,
    fingerprint: Option<String>,
    suites: Vec<String>,
    components: Vec<String>,
) -> Result<Value> {
    let plain = name.is_none()
        && key.is_none()
        && fingerprint.is_none()
        && suites.is_empty()
        && components.is_empty();
    let mut obj = serde_json::Map::new();
    match source.split_once(':') {
        Some((kind, rest)) if SHORTHANDS.contains(&kind) => {
            if plain {
                return Ok(Value::String(source.to_string()));
            }
            obj.insert(kind.to_string(), rest.into());
        }
        Some(("http" | "https", _)) => {
            obj.insert("url".to_string(), source.into());
        }
        _ => {
            return Err(usage(format!(
                "`{source}`: give ppa:<owner>/<name>, copr:<owner>/<project>, \
                 obs:<project>/<repository> or the https address of a repository"
            )));
        }
    }
    let fields = [
        ("name", name.map(Value::from)),
        ("key", key.map(Value::from)),
        (
            "fingerprint",
            fingerprint.map(|f| normalise_fingerprint(&f).into()),
        ),
        ("suites", (!suites.is_empty()).then(|| suites.into())),
        (
            "components",
            (!components.is_empty()).then(|| components.into()),
        ),
    ];
    for (k, v) in fields {
        if let Some(v) = v {
            obj.insert(k.to_string(), v);
        }
    }
    Ok(Value::Object(obj))
}

pub(super) enum RepoArg {
    /// A new entry, as it goes into rot.json.
    Entry(Value),
    /// A declared repository's name or source.
    Named(String),
}

pub(super) fn edit_repo(
    ctx: &Ctx,
    op: Op,
    distro: &str,
    arg: RepoArg,
    dry_run: bool,
) -> Result<()> {
    refuse_sudo()?;
    let distros = require_distros()?;
    let d = find_distro(&distros, distro)?;
    if let RepoArg::Entry(v) = &arg {
        check_repo_for(d, v).map_err(|e| usage(format!("{e:#}")))?;
    }
    let dir = ctx.flake_dir()?.to_path_buf();
    ctx.host()?;

    let _lock = (!dry_run).then(take_lock).transpose()?;
    let mut doc = Document::load(&dir)?;
    let mut lists = foreign_repos(&doc).map_err(|e| {
        anyhow!(
            "{}: foreign.repos: {e:#}\nhint: fix it with `rot edit rot`; nothing was changed",
            doc.path.display()
        )
    })?;
    let running = read_declared(Path::new(FOREIGN_DIR), &d.id)?.unwrap_or_default();
    let entries = lists.entry(d.id.clone()).or_default();
    let name = match arg {
        RepoArg::Entry(v) => {
            let id = parse_repo(&v)?;
            match entries
                .iter()
                .find(|e| parse_repo(e).is_ok_and(|x| x.name == id.name))
            {
                Some(old) if *old == v => note(format_args!(
                    "{} is already in {}",
                    id.label(),
                    doc.path.display()
                )),
                Some(old) => bail!(
                    "{}: {} already declares a repository named {} ({}); remove it first or \
                     choose another --name",
                    d.id,
                    doc.path.display(),
                    id.name,
                    parse_repo(old).map(|x| x.label()).unwrap_or_default()
                ),
                None if running.repos.iter().any(|r| r.name == id.name) => bail!(
                    "{}: your Nix configuration already declares a repository named {} \
                     (rot.foreign.repos); choose another --name; nothing was changed",
                    d.id,
                    id.name
                ),
                None => entries.push(v),
            }
            id.name
        }
        RepoArg::Named(arg) => {
            let found = entries
                .iter()
                .filter_map(|e| parse_repo(e).ok())
                .find(|x| x.is(&arg))
                .map(|x| x.name);
            let Some(name) = found else {
                if running.repos.iter().any(|r| r.is(&arg)) {
                    bail!(
                        "{}: {arg} is not in {} but declared in your Nix configuration \
                         (rot.foreign.repos); remove it there with `rot edit`; nothing was changed",
                        d.id,
                        doc.path.display()
                    );
                }
                let names: Vec<String> = running.repos.iter().map(|r| r.name.clone()).collect();
                bail!(
                    "{}: no repository {arg} is declared{}; nothing was changed",
                    d.id,
                    if names.is_empty() {
                        String::new()
                    } else {
                        format!(" (declared: {})", names.join(", "))
                    }
                );
            };
            entries.retain(|e| parse_repo(e).map_or(true, |x| x.name != name));
            name
        }
    };

    set_foreign_repos(&mut doc, &lists);
    let declared_now = running.repos.iter().any(|r| r.name == name);
    if !doc.changed()? && declared_now == (op == Op::Add) {
        note("nothing to change: the running system already declares exactly this");
        note(format_args!(
            "run `rot pkg sync {}` if your container is behind",
            d.id
        ));
        return Ok(());
    }
    if dry_run {
        return settings::preview_edit(ctx, &doc, After::Stage(Mode::Switch));
    }
    settings::commit(ctx, &doc, After::Stage(Mode::Switch), |built| {
        let built_decl = read_declared(&built.join("etc/rot/foreign"), &d.id)?.unwrap_or_default();
        let present = built_decl.repos.iter().any(|r| r.name == name);
        match op {
            Op::Add if !present => return Err(not_read(&doc, &format!("repository {name}"))),
            Op::Remove if present => warn(format_args!(
                "repository {name} is still declared in the new system: remove it from \
                 rot.foreign.repos in your .nix files as well"
            )),
            _ => {}
        }
        Ok(())
    })?;

    if tools::is_root() {
        note(
            "containers belong to users: each user's rot-foreign service applies the change in \
             their own session",
        );
        return Ok(());
    }
    if op == Op::Add && running.packages.is_empty() && container_exists(ctx, &d.id)? == Some(false)
    {
        note(format_args!(
            "{name} is added to your container with the first package you declare for {}",
            d.id
        ));
        return Ok(());
    }
    sync_after_switch(ctx, [&d.id])
}

/// `rot pkg repo check`: fetch and verify each declared repository's key and
/// index (the network is only used here and when syncing).
pub(super) fn check_repos(ctx: &Ctx, distro: Option<&str>) -> Result<()> {
    require_user("repo check")?;
    let distros = require_distros()?;
    let user = current_user();
    let ids: Vec<String> = match distro {
        Some(id) => vec![find_distro(&distros, id)?.id.clone()],
        None => load_declared(Path::new(FOREIGN_DIR))?
            .into_iter()
            .filter(|(id, d)| {
                !d.repos.is_empty()
                    && d.applies_to(user.as_deref())
                    && distros.iter().any(|x| &x.id == id && x.available())
            })
            .map(|(id, _)| id)
            .collect(),
    };
    if ids.is_empty() {
        note("no repositories are declared for you; nothing to check");
        return Ok(());
    }
    let mut failed = Vec::new();
    for id in &ids {
        if container_exists(ctx, id)? == Some(false) {
            note(format_args!(
                "skipping {id}: container {} does not exist yet (`rot pkg sync {id}` creates it)",
                container_name(id)
            ));
            continue;
        }
        let what = format!("checking the repositories of {}", container_name(id));
        if let Err(e) = run_sync_tool(ctx, &["--check-repos"], id, &what) {
            if e.downcast_ref::<Cancelled>().is_some() {
                return Err(e);
            }
            failed.push(id.as_str());
        }
    }
    if !failed.is_empty() {
        bail!(
            "repositories of {} have problems; see above",
            failed.join(", ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repo_entries() {
        let id = |v: Value| {
            parse_repo(&v)
                .map(|x| (x.label(), x.kind, x.name))
                .map(|(l, k, n)| (k, n, l))
        };
        assert_eq!(
            id(json!("ppa:deadsnakes/ppa")).unwrap(),
            (
                "ppa".into(),
                "ppa-deadsnakes-ppa".into(),
                "ppa:deadsnakes/ppa".into()
            )
        );
        assert_eq!(
            id(json!("copr:@kdesig/kde")).unwrap().1,
            "copr-group-kdesig-kde"
        );
        assert_eq!(
            id(json!("obs:home:user:project/openSUSE_Tumbleweed"))
                .unwrap()
                .1,
            "obs-home-user-project-openSUSE_Tumbleweed"
        );
        assert_eq!(id(json!({"ppa": "a/b", "name": "x"})).unwrap().1, "x");
        for bad in [
            json!("ppa:Upper/ppa"),
            json!("ppa:a/b/c"),
            json!("deb:a/b"),
            json!({"ppa": "a/b", "copr": "c/d"}),
            json!({"ppa": "a/b", "key": "https://k"}),
            json!({"url": "https://r", "key": "https://k", "name": "r"}),
            json!({"url": "https://r", "key": "http://k", "name": "r",
                   "fingerprint": "0123456789ABCDEF0123456789ABCDEF01234567"}),
            json!({"url": "https://r", "key": "https://k", "name": "r", "fingerprint": "ABCD"}),
            json!({"url": "https://r", "bogus": 1}),
        ] {
            assert!(id(bad.clone()).is_err(), "{bad}");
        }
        let v = repo_entry(
            "https://packages.example.org/apt",
            Some("example".into()),
            Some("https://packages.example.org/key.asc".into()),
            Some("0123 4567 89ab cdef 0123 4567 89AB CDEF 0123 4567".into()),
            vec!["stable".into()],
            vec![],
        )
        .unwrap();
        assert_eq!(
            v["fingerprint"],
            json!("0123456789ABCDEF0123456789ABCDEF01234567")
        );
        assert_eq!(id(v).unwrap().1, "example");
        assert_eq!(
            repo_entry("ppa:a/b", None, None, None, vec![], vec![]).unwrap(),
            json!("ppa:a/b")
        );
    }
}
