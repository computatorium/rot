//! Launch counts in `$XDG_STATE_HOME/rot/launch-history`: one
//! `count<TAB>id` per line, at most `limit` lines (lowest counts dropped),
//! written atomically.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct History {
    counts: HashMap<String, u32>,
}

pub fn path() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_state_home()?.join("rot/launch-history"))
}

impl History {
    pub fn parse(text: &str) -> History {
        let counts = text
            .lines()
            .filter_map(|l| {
                let (n, id) = l.split_once('\t')?;
                Some((id.to_string(), n.trim().parse().ok()?))
            })
            .collect();
        History { counts }
    }

    pub fn load(p: &Path) -> History {
        rot_sys::fsutil::read_capped(p, 1 << 20)
            .map(|t| History::parse(&t))
            .unwrap_or_default()
    }

    pub fn count(&self, id: &str) -> u32 {
        self.counts.get(id).copied().unwrap_or(0)
    }

    pub fn bump(&mut self, id: &str) {
        let c = self.counts.entry(id.to_string()).or_insert(0);
        *c = c.saturating_add(1);
    }

    /// Serialize, keeping the `limit` most used entries.
    pub fn render(&self, limit: usize) -> String {
        let mut v: Vec<(&String, &u32)> = self.counts.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        v.truncate(limit);
        v.iter().map(|(id, n)| format!("{n}\t{id}\n")).collect()
    }

    pub fn save(&self, p: &Path, limit: usize) -> Result<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        rot_sys::fsutil::atomic_write(p, self.render(limit).as_bytes(), 0o600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_bound() {
        let mut h = History::parse("3\tfoot.desktop\n1\tb.desktop\nbad line\nx\ty\n");
        assert_eq!(h.count("foot.desktop"), 3);
        assert_eq!(h.count("y"), 0);
        h.bump("b.desktop");
        h.bump("c.desktop");
        let r = h.render(2);
        assert_eq!(r, "3\tfoot.desktop\n2\tb.desktop\n");
        assert_eq!(History::parse(&r).count("b.desktop"), 2);
    }
}
