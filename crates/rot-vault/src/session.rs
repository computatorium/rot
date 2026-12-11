use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rot_kdbx::file::{self, Backup, Identity, SaveReport, VaultFile};
use rot_kdbx::merge::{self, MergeReport};
use rot_kdbx::{CompositeKey, Database, Uuid};
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;
use zeroize::Zeroizing;

use crate::autotype::{self, Step};
use crate::edit::{self, Applied, Edit, EntryDraft, VaultSettings};
use crate::error::{Result, VaultError};
use crate::genhistory;
use crate::health::{self, HealthOptions, HealthReport};
use crate::otp::{self, TotpCode};
use crate::paths;
use crate::pwned;
use crate::refs;
use crate::search::{self, Index};
use crate::sshagent::{self, Askpass, SshEntry};
use crate::unlock::{self, KdfKind, Security};
use crate::view::{
    self, EntryDetail, EntrySummary, GroupSummary, HealthFlags, VaultInfo, trash_id,
};

const KDF_TARGET: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Synced {
    Unchanged,
    Reloaded,
    Merged(MergeReport),
}

pub struct NewVault {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolve {
    Found(Uuid),
    Ambiguous(Vec<(Uuid, String)>),
    Missing,
}

pub struct Session {
    db: Database,
    key: CompositeKey,
    file: VaultFile,
    backup: Backup,
    dirty: bool,
    flags: HashMap<Uuid, HealthFlags>,
    pwned: pwned::Cache,
}

pub fn conflicts(vault: &Path) -> Vec<PathBuf> {
    file::conflict_copies(vault)
}

fn now() -> i64 {
    rot_core::fmt::now()
}

impl Session {
    pub fn open(path: &Path, key: CompositeKey, backup: Backup) -> Result<Session> {
        let (db, file) = file::load(path, &key)?;
        Ok(Session::assemble(db, key, file, backup))
    }

    pub fn create(
        path: &Path,
        key: CompositeKey,
        new: NewVault,
        backup: Backup,
    ) -> Result<Session> {
        if fs::metadata(path).is_ok() {
            return Err(VaultError::Exists(path.display().to_string()));
        }
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(rot_kdbx::Error::from)?;
        }
        let mut db = Database::new(&new.name, now())?;
        db.settings.kdf.calibrate(KDF_TARGET);
        let mut file = VaultFile {
            path: path.to_path_buf(),
            identity: Identity {
                len: 0,
                mtime_ns: 0,
                ino: 0,
                digest: [0; 32],
            },
        };
        file::save(&mut db, &key, &mut file, &backup)?;
        Ok(Session::assemble(db, key, file, backup))
    }

    fn assemble(db: Database, key: CompositeKey, file: VaultFile, backup: Backup) -> Session {
        Session {
            db,
            key,
            file,
            backup,
            dirty: false,
            flags: HashMap::new(),
            pwned: pwned::Cache::new(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.file.path
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn info(&self) -> VaultInfo {
        let trash = trash_id(&self.db);
        let (mut entries, mut in_trash) = (0, 0);
        self.db.walk_entries(&mut |chain, _| {
            if trash.is_some_and(|t| chain.iter().any(|g| g.uuid == t)) {
                in_trash += 1;
            } else {
                entries += 1;
            }
        });
        VaultInfo {
            name: self.db.meta.name.clone(),
            path: self.file.path.clone(),
            entries,
            groups: view::group_summaries(&self.db).len(),
            trash: in_trash,
            version: self.db.version,
            cipher: view::cipher_label(self.db.settings.cipher).to_string(),
            kdf: view::kdf_label(&self.db.settings.kdf),
        }
    }

    pub fn summaries(&self) -> (Vec<EntrySummary>, Vec<GroupSummary>) {
        let at = now();
        let mut entries = Vec::new();
        self.db.walk_entries(&mut |chain, entry| {
            entries.push(view::summary(&self.db, chain, entry, &self.flags, at));
        });
        (entries, view::group_summaries(&self.db))
    }

    pub fn index(&self) -> Index {
        let at = now();
        let mut rows = Vec::new();
        self.db.walk_entries(&mut |chain, entry| {
            let notes = view::text(entry, view::NOTES).to_string();
            rows.push((
                view::summary(&self.db, chain, entry, &self.flags, at),
                notes,
            ));
        });
        Index::new(rows)
    }

    pub fn search(&self, query: &str) -> Vec<Uuid> {
        search::query(&self.index(), query)
    }

    pub fn detail(&self, id: Uuid) -> Option<EntryDetail> {
        let (chain, entry) = self.db.find_entry(id)?;
        let summary = view::summary(&self.db, &chain, entry, &self.flags, now());
        Some(view::detail(summary, entry))
    }

    pub fn draft(&self, id: Uuid) -> Option<EntryDraft> {
        let (_, entry) = self.db.find_entry(id)?;
        Some(edit::draft_of(entry))
    }

    pub fn reveal(&self, id: Uuid, field: &str) -> Option<Secret> {
        let (_, entry) = self.db.find_entry(id)?;
        let raw = entry.field(field)?.as_str();
        let mut expanded = refs::expand(&self.db, entry, raw, now());
        Some(Secret::new(std::mem::take(&mut *expanded)))
    }

    pub fn totp(&self, id: Uuid, at: i64) -> Option<TotpCode> {
        let (_, entry) = self.db.find_entry(id)?;
        Some(otp::code(&view::otp_spec(entry)?, at))
    }

    pub fn resolve(&self, path: &str, with_trash: bool) -> Resolve {
        let wanted = paths::path_of(&paths::split(path), "");
        let wanted = wanted.trim_end_matches('/').to_string();
        let (entries, _) = self.summaries();
        let matched = |binned: bool| -> Vec<&EntrySummary> {
            let pool: Vec<&EntrySummary> =
                entries.iter().filter(|e| e.in_trash == binned).collect();
            let exact: Vec<&EntrySummary> =
                pool.iter().copied().filter(|e| e.path == wanted).collect();
            if exact.is_empty() {
                let tail = format!("/{wanted}");
                pool.into_iter()
                    .filter(|e| e.path.ends_with(&tail))
                    .collect()
            } else {
                exact
            }
        };
        let mut found = matched(false);
        if found.is_empty() && with_trash {
            found = matched(true);
        }
        match found.as_slice() {
            [] => Resolve::Missing,
            [one] => Resolve::Found(one.id),
            many => Resolve::Ambiguous(
                many.iter()
                    .map(|e| (e.id, format!("{} ({})", e.path, e.username)))
                    .collect(),
            ),
        }
    }

    pub fn apply(&mut self, edit: Edit, at: i64) -> Result<Applied> {
        let touched = match &edit {
            Edit::Update { id, .. } | Edit::RestoreHistory { id, .. } => Some(*id),
            _ => None,
        };
        let applied = edit::apply(&mut self.db, edit, at)?;
        if let Some(id) = touched {
            self.flags.remove(&id);
        }
        self.dirty = true;
        Ok(applied)
    }

    pub fn save(&mut self) -> Result<SaveReport> {
        let report = file::save(&mut self.db, &self.key, &mut self.file, &self.backup)?;
        self.dirty = false;
        Ok(report)
    }

    pub fn sync(&mut self) -> Result<Synced> {
        if !file::changed(&self.file)? {
            return Ok(Synced::Unchanged);
        }
        let (disk, file) = file::load(&self.file.path, &self.key).map_err(|e| match e {
            rot_kdbx::Error::WrongKey => rot_kdbx::Error::KeyChangedOnDisk,
            other => other,
        })?;
        self.flags.clear();
        if self.dirty {
            let report = merge::merge(&mut self.db, &disk, now());
            self.file = file;
            return Ok(Synced::Merged(report));
        }
        self.db = disk;
        self.file = file;
        Ok(Synced::Reloaded)
    }

    pub fn merge_file(&mut self, other: &Path, key: Option<&CompositeKey>) -> Result<MergeReport> {
        let (theirs, _) = file::load(other, key.unwrap_or(&self.key))?;
        let report = merge::merge(&mut self.db, &theirs, now());
        if report != MergeReport::default() {
            self.dirty = true;
            self.flags.clear();
        }
        Ok(report)
    }

    pub(crate) fn database(&self) -> &Database {
        &self.db
    }

    pub(crate) fn database_mut(&mut self) -> &mut Database {
        self.dirty = true;
        self.flags.clear();
        &mut self.db
    }

    pub fn health(&mut self, opts: &HealthOptions) -> HealthReport {
        self.health_cancellable(opts, &CancelToken::new())
    }

    pub fn health_cancellable(
        &mut self,
        opts: &HealthOptions,
        cancel: &CancelToken,
    ) -> HealthReport {
        let report = health::analyse(&self.db, opts, now(), &mut self.pwned, cancel);
        self.flags = report.items.iter().map(|i| (i.id, i.flags)).collect();
        report
    }

    pub fn attachment(&self, id: Uuid, name: &str) -> Option<Zeroizing<Vec<u8>>> {
        let (_, entry) = self.db.find_entry(id)?;
        let found = entry.attachments.iter().find(|a| a.name == name)?;
        Some(Zeroizing::new(found.binary.data.to_vec()))
    }

    pub fn settings(&self) -> VaultSettings {
        let m = &self.db.meta;
        VaultSettings {
            name: m.name.clone(),
            description: m.description.clone(),
            default_username: m.default_username.clone(),
            history_max_items: m.history_max_items,
            history_max_size: m.history_max_size,
            recycle_bin_enabled: m.recycle_bin_enabled,
            compression: self.db.settings.compression,
        }
    }

    pub fn change_key(&mut self, key: CompositeKey) -> Result<()> {
        self.db.settings.kdf.reseed()?;
        self.db.meta.master_key_changed = now();
        self.key = key;
        self.dirty = true;
        Ok(())
    }

    pub fn security(&self) -> Security {
        Security {
            cipher: self.db.settings.cipher,
            kdf: KdfKind::of(&self.db.settings.kdf),
        }
    }

    pub fn set_security(&mut self, security: Security, target: Duration) -> Result<()> {
        self.db.settings.kdf = unlock::calibrated(&self.db.settings.kdf, security.kdf, target)?;
        self.db.settings.cipher = security.cipher;
        self.db.meta.settings_changed = now();
        self.dirty = true;
        Ok(())
    }

    pub fn revision(&self, id: Uuid, index: usize) -> Option<EntryDraft> {
        let (_, entry) = self.db.find_entry(id)?;
        Some(edit::draft_of(entry.history.get(index)?))
    }

    pub fn autotype(
        &self,
        id: Uuid,
        window: Option<&str>,
        sequence: Option<&str>,
    ) -> Result<Vec<Step>> {
        let (chain, entry) = self.db.find_entry(id).ok_or(VaultError::NoEntry)?;
        if !autotype::enabled(&chain, entry) {
            return Err(VaultError::Invalid(
                "auto-type is switched off for this entry".into(),
            ));
        }
        let chosen = match sequence {
            Some(s) => s,
            None => autotype::choose(&chain, entry, window).ok_or_else(|| {
                VaultError::Invalid("no auto-type association matches that window".into())
            })?,
        };
        Ok(autotype::compile(&self.db, entry, chosen, now()))
    }

    pub fn autotype_matches(&self, window: &str) -> Vec<Uuid> {
        let trash = trash_id(&self.db);
        let mut found = Vec::new();
        self.db.walk_entries(&mut |chain, entry| {
            let binned = trash.is_some_and(|t| chain.iter().any(|g| g.uuid == t));
            if !binned && autotype::matches(chain, entry, window) {
                found.push(entry.uuid);
            }
        });
        found
    }

    pub fn ssh_entries(&self) -> Vec<SshEntry> {
        let trash = trash_id(&self.db);
        let mut found = Vec::new();
        self.db.walk_entries(&mut |chain, entry| {
            if trash.is_some_and(|t| chain.iter().any(|g| g.uuid == t)) {
                return;
            }
            if let Some(settings) = sshagent::settings_of(entry) {
                let names = paths::chain_names(chain);
                let title = view::text(entry, view::TITLE);
                let path = paths::path_of(&names, title);
                found.push(sshagent::describe(entry.uuid, path, entry, settings));
            }
        });
        found
    }

    pub fn ssh_add(&self, id: Uuid, askpass: &Askpass) -> Result<()> {
        let (_, entry) = self.db.find_entry(id).ok_or(VaultError::NoEntry)?;
        sshagent::add(entry, askpass)
    }

    pub fn ssh_remove(&self, id: Uuid) -> Result<()> {
        let (_, entry) = self.db.find_entry(id).ok_or(VaultError::NoEntry)?;
        sshagent::remove(entry)
    }

    pub fn ssh_load_at_open(&self, askpass: &Askpass) -> Vec<(Uuid, VaultError)> {
        self.ssh_each(|s| s.add_at_open, |entry| sshagent::add(entry, askpass))
    }

    pub fn ssh_unload_at_close(&self) -> Vec<(Uuid, VaultError)> {
        self.ssh_each(|s| s.remove_at_close, sshagent::remove)
    }

    fn ssh_each(
        &self,
        wanted: impl Fn(&rot_kdbx::keeagent::Settings) -> bool,
        act: impl Fn(&rot_kdbx::Entry) -> Result<()>,
    ) -> Vec<(Uuid, VaultError)> {
        let mut failed = Vec::new();
        self.db.walk_entries(&mut |_, entry| {
            let selected = sshagent::settings_of(entry).is_some_and(|s| s.allow_use && wanted(&s));
            if let Some(error) = selected.then(|| act(entry)).and_then(Result::err) {
                failed.push((entry.uuid, error));
            }
        });
        failed
    }

    pub fn generator_history(&self) -> Vec<genhistory::Item> {
        genhistory::list(&self.db.meta.custom_data)
    }

    pub fn generator_push(&mut self, item: &genhistory::Item, cap: usize) {
        let at = now();
        genhistory::push(&mut self.db.meta.custom_data, item, cap, at);
        self.db.meta.settings_changed = at;
        self.dirty = true;
    }

    pub fn generator_clear(&mut self) {
        genhistory::clear(&mut self.db.meta.custom_data);
        self.db.meta.settings_changed = now();
        self.dirty = true;
    }
}
