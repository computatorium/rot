use std::collections::HashMap;

use crate::field::Field;
use crate::library::{Library, TrackId};

const DURATION_TOLERANCE_MS: u32 = 3000;

pub fn find(lib: &Library, ids: &[u32]) -> Vec<Vec<u32>> {
    let mut by_name: HashMap<(String, String), Vec<u32>> = HashMap::new();
    let mut by_mbid: HashMap<&str, Vec<u32>> = HashMap::new();
    for id in ids {
        let Some(t) = lib.track(TrackId(*id)) else {
            continue;
        };
        let mb = t.text(t.rec.mb_track);
        if !mb.is_empty() {
            by_mbid.entry(mb).or_default().push(*id);
        }
        let title = Field::Title.text(&t).to_lowercase();
        if title.is_empty() {
            continue;
        }
        by_name
            .entry((Field::Artist.text(&t).to_lowercase(), title))
            .or_default()
            .push(*id);
    }
    let mut groups: Vec<Vec<u32>> = Vec::new();
    for (_, mut members) in by_name {
        members.sort_by_key(|id| lib.recs.get(*id as usize).map_or(0, |r| r.duration_ms));
        let mut run: Vec<u32> = Vec::new();
        let mut last = 0u32;
        for id in members {
            let d = lib.recs.get(id as usize).map_or(0, |r| r.duration_ms);
            if !run.is_empty() && d.saturating_sub(last) > DURATION_TOLERANCE_MS {
                if run.len() > 1 {
                    groups.push(std::mem::take(&mut run));
                } else {
                    run.clear();
                }
            }
            run.push(id);
            last = d;
        }
        if run.len() > 1 {
            groups.push(run);
        }
    }
    for (_, members) in by_mbid {
        if members.len() > 1 && !groups.iter().any(|g| members.iter().all(|m| g.contains(m))) {
            groups.push(members);
        }
    }
    for g in &mut groups {
        g.sort_unstable();
    }
    groups.sort();
    groups
}
