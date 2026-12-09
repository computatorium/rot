//! Arch Linux news: items published since the last full system upgrade.
//!
//! Manual interventions are announced on archlinux.org/news; reading them
//! before `pacman -Syu` is the Arch way. `rot update` shows unread items
//! first. The feed is fetched with curl (a pacman dependency); the last
//! upgrade time comes from pacman's own log, so no extra state is kept.

use anyhow::Result;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use serde::Serialize;

pub const FEED: &str = "https://archlinux.org/feeds/news/";
pub const PACMAN_LOG: &str = "/var/log/pacman.log";
/// How much of the end of pacman.log is searched for the last upgrade.
const LOG_TAIL: u64 = 8 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Item {
    pub title: String,
    pub link: String,
    /// Unix seconds.
    pub published: i64,
}

use crate::locale::CivilDate;

/// Days since 1970-01-01 of a calendar date, `None` if it does not exist.
fn epoch_day(y: i64, m: i64, d: i64) -> Option<i64> {
    let date = CivilDate::new(
        i32::try_from(y).ok()?,
        u8::try_from(m).ok()?,
        u8::try_from(d).ok()?,
    )?;
    Some(date.days())
}

fn offset_secs(tz: &str) -> Option<i64> {
    match tz {
        "GMT" | "UTC" | "UT" | "Z" => Some(0),
        _ => {
            let (sign, rest) = match tz.as_bytes().first()? {
                b'+' => (1, &tz[1..]),
                b'-' => (-1, &tz[1..]),
                _ => return None,
            };
            let rest = rest.replace(':', "");
            if rest.len() != 4 || !rest.is_ascii() {
                return None;
            }
            let h: i64 = rest[..2].parse().ok()?;
            let m: i64 = rest[2..].parse().ok()?;
            Some(sign * (h * 3600 + m * 60))
        }
    }
}

fn hms(s: &str) -> Option<i64> {
    let mut it = s.split(':').map(|p| p.parse::<i64>().ok());
    Some(it.next()?? * 3600 + it.next()?? * 60 + it.next().flatten().unwrap_or(0))
}

/// RFC 2822 date as used in RSS: `Sat, 01 Nov 2025 12:00:00 +0000`.
pub fn parse_rfc2822(s: &str) -> Option<i64> {
    let s = s.split_once(',').map_or(s, |(_, r)| r).trim();
    let p: Vec<&str> = s.split_whitespace().collect();
    let [day, mon, year, time, tz, ..] = p.as_slice() else {
        return None;
    };
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|m| m == mon)? as i64
        + 1;
    let days = epoch_day(year.parse().ok()?, month, day.parse().ok()?)?;
    Some(days * 86_400 + hms(time)? - offset_secs(tz)?)
}

/// pacman log timestamp: `2026-12-08T21:30:00-0600`.
pub fn parse_log_time(s: &str) -> Option<i64> {
    let (date, rest) = s.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let tz_at = rest.find(['+', '-', 'Z'])?;
    let (time, tz) = rest.split_at(tz_at);
    Some(epoch_day(y, m, day)? * 86_400 + hms(time)? - offset_secs(tz)?)
}

/// Time of the last `starting full system upgrade` in pacman's log text.
pub fn last_upgrade(log: &str) -> Option<i64> {
    log.lines()
        .rev()
        .find(|l| l.contains("[PACMAN] starting full system upgrade"))
        .and_then(|l| l.strip_prefix('['))
        .and_then(|l| l.split_once(']'))
        .and_then(|(ts, _)| parse_log_time(ts))
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn tag<'a>(item: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = item.find(&open)? + open.len();
    let end = item[start..].find(&close)? + start;
    let v = item[start..end].trim();
    Some(
        v.strip_prefix("<![CDATA[")
            .and_then(|x| x.strip_suffix("]]>"))
            .unwrap_or(v),
    )
}

/// Parse the RSS feed's items. Malformed items are skipped.
pub fn parse_feed(xml: &str) -> Vec<Item> {
    xml.split("<item>")
        .skip(1)
        .filter_map(|it| {
            let it = it.split("</item>").next()?;
            Some(Item {
                title: unescape(tag(it, "title")?),
                link: unescape(tag(it, "link")?),
                published: parse_rfc2822(tag(it, "pubDate")?)?,
            })
        })
        .collect()
}

pub fn fetch() -> Result<Vec<Item>> {
    let f = Cmd::tool("curl")?
        .args([
            "-fsSL",
            "--max-time",
            "15",
            "--max-filesize",
            "8M",
            "--proto",
            "=https",
            FEED,
        ])
        .capture(&CancelToken::new())?;
    if !f.success() {
        anyhow::bail!(f.describe_failure("fetching Arch news"));
    }
    Ok(parse_feed(&f.stdout_str()))
}

/// News published after the last full upgrade (all news if the log has none).
pub fn unread() -> Result<Vec<Item>> {
    // The last full upgrade is near the end; pacman.log grows for years.
    let log =
        rot_sys::fsutil::read_tail(std::path::Path::new(PACMAN_LOG), LOG_TAIL).unwrap_or_default();
    Ok(filter_unread(fetch()?, &log))
}

/// The items published after the last full upgrade in `log`.
pub fn filter_unread(items: Vec<Item>, log: &str) -> Vec<Item> {
    let since = last_upgrade(log).unwrap_or(i64::MIN);
    items.into_iter().filter(|i| i.published > since).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(parse_rfc2822("Thu, 01 Jan 1970 00:00:00 +0000"), Some(0));
        assert_eq!(
            parse_rfc2822("Sat, 01 Nov 2025 12:00:00 +0100"),
            Some(1_761_994_800)
        );
        assert_eq!(
            parse_log_time("2025-11-01T11:00:00+0000"),
            Some(1_761_994_800)
        );
        assert_eq!(
            parse_log_time("2025-11-01T05:00:00-0600"),
            Some(1_761_994_800)
        );
        assert_eq!(parse_rfc2822("garbage"), None);
        // Non-ASCII offsets must not panic on a char boundary.
        assert_eq!(parse_rfc2822("Sat, 01 Nov 2025 12:00:00 +é12"), None);
        assert_eq!(parse_log_time("2025-11-01T05:00:00-é12"), None);
        assert_eq!(parse_log_time("2025-11-01"), None);
    }

    #[test]
    fn feed_and_log() {
        let xml = "<rss><channel><item><title>Foo &amp; bar requires manual intervention</title>\
            <link>https://archlinux.org/news/foo/</link><pubDate>Sat, 01 Nov 2025 12:00:00 +0000</pubDate></item>\
            <item><title>broken</title></item></channel></rss>";
        let v = parse_feed(xml);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "Foo & bar requires manual intervention");
        let log = "[2025-10-01T10:00:00+0000] [PACMAN] starting full system upgrade\n\
                   [2025-11-02T10:00:00+0000] [PACMAN] Running 'pacman -S htop'\n";
        let since = last_upgrade(log).unwrap();
        assert!(v[0].published > since);
        assert_eq!(filter_unread(v.clone(), log).len(), 1);
        let upgraded =
            format!("{log}[2025-12-01T10:00:00+0000] [PACMAN] starting full system upgrade\n");
        assert!(filter_unread(v, &upgraded).is_empty());
    }
}
