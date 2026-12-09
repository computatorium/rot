use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};
use rot_core::config::PrivacyConfig;
use rot_core::locale::CivilDate;

use crate::trash;

const XBEL_EMPTY: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xbel version=\"1.0\"\n      xmlns:bookmark=\"http://www.freedesktop.org/standards/desktop-bookmarks\"\n      xmlns:mime=\"http://www.freedesktop.org/standards/shared-mime-info\">\n</xbel>\n";
const XBEL_CAP: u64 = 32 << 20;
const BOOKMARK_OPEN: &str = "<bookmark ";
const BOOKMARK_CLOSE: &str = "</bookmark>";
const TEMP_DIR: &str = "/var/tmp";
const DAY: u64 = 86_400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cleaned {
    pub recent: usize,
    pub trash: usize,
    pub temp: usize,
}

fn recent_file() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_data_home()?.join("recently-used.xbel"))
}

pub fn clear_recent() -> Result<()> {
    rot_sys::fsutil::atomic_write(&recent_file()?, XBEL_EMPTY.as_bytes(), 0o600)
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let start = tag.find(&key)? + key.len();
    let len = tag.get(start..)?.find('"')?;
    tag.get(start..start + len)
}

fn unix_of(iso: &str) -> Option<i64> {
    let (date, time) = iso.trim_end_matches('Z').split_once('T')?;
    let mut d = date.split('-');
    let y = d.next()?.parse::<i32>().ok()?;
    let m = d.next()?.parse::<u8>().ok()?;
    let day = d.next()?.parse::<u8>().ok()?;
    let mut t = time.split('.').next()?.split(':');
    let h = t.next()?.parse::<i64>().ok()?;
    let mi = t.next()?.parse::<i64>().ok()?;
    let s = t.next()?.parse::<i64>().ok()?;
    let civil = CivilDate::new(y, m, day)?;
    Some(civil.days() * 86_400 + h * 3600 + mi * 60 + s)
}

pub fn expire_recent(days: u32) -> Result<usize> {
    let path = recent_file()?;
    let Some(text) = rot_sys::fsutil::read_opt(&path)? else {
        return Ok(0);
    };
    if text.len() as u64 > XBEL_CAP {
        return Ok(0);
    }
    let cutoff = rot_core::fmt::now() - i64::from(days) * DAY as i64;
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    let mut dropped = 0;
    while let Some(start) = rest.find(BOOKMARK_OPEN) {
        let Some(end) = rest
            .get(start..)
            .and_then(|r| r.find(BOOKMARK_CLOSE))
            .map(|i| start + i + BOOKMARK_CLOSE.len())
        else {
            break;
        };
        let block = rest.get(start..end).unwrap_or_default();
        let head = block.split('>').next().unwrap_or_default();
        let stamp = attribute(head, "visited")
            .or_else(|| attribute(head, "modified"))
            .and_then(unix_of);
        out.push_str(rest.get(..start).unwrap_or_default());
        let tail = rest.get(end..).unwrap_or_default();
        if stamp.is_some_and(|t| t < cutoff) {
            dropped += 1;
            rest = tail.strip_prefix('\n').unwrap_or(tail);
        } else {
            out.push_str(block);
            rest = tail;
        }
    }
    out.push_str(rest);
    if dropped > 0 {
        rot_sys::fsutil::atomic_write(&path, out.as_bytes(), 0o600)?;
    }
    Ok(dropped)
}

fn older_than(path: &Path, days: u32) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    let newest = [meta.modified(), meta.accessed()]
        .into_iter()
        .flatten()
        .filter_map(|t| t.duration_since(UNIX_EPOCH).ok())
        .max();
    let cutoff = rot_core::fmt::now() - i64::from(days) * DAY as i64;
    newest.is_some_and(|t| i64::try_from(t.as_secs()).is_ok_and(|t| t < cutoff))
}

fn remove_any(path: &Path) -> io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

pub fn expire_trash(days: u32) -> Result<usize> {
    let home = trash::home_trash(&rot_sys::fsutil::xdg_data_home()?);
    let mounts: Vec<PathBuf> = rot_sys::fsutil::mounts()
        .into_iter()
        .map(|m| m.target)
        .collect();
    let dirs = trash::roots(&home, &mounts, rot_sys::user::uid());
    let mut removed = 0;
    for e in trash::entries(&dirs) {
        if older_than(&e.info, days) && remove_any(&e.file).is_ok() {
            let _ = std::fs::remove_file(&e.info);
            removed += 1;
        }
    }
    Ok(removed)
}

pub fn expire_temp(days: u32) -> Result<usize> {
    let uid = rot_sys::user::uid();
    let mut removed = 0;
    let entries = std::fs::read_dir(TEMP_DIR).with_context(|| format!("reading {TEMP_DIR}"))?;
    for e in entries.flatten() {
        let path = e.path();
        let mine = std::fs::symlink_metadata(&path)
            .map(|m| std::os::unix::fs::MetadataExt::uid(&m) == uid)
            .unwrap_or(false);
        if mine && older_than(&path, days) && remove_any(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

pub fn clean(policy: &PrivacyConfig) -> Result<Cleaned> {
    let mut done = Cleaned::default();
    if policy.recent_days > 0 {
        done.recent = expire_recent(policy.recent_days)?;
    }
    if policy.trash_days > 0 {
        done.trash = expire_trash(policy.trash_days)?;
    }
    if policy.temp_days > 0 {
        done.temp = expire_temp(policy.temp_days)?;
    }
    Ok(done)
}
