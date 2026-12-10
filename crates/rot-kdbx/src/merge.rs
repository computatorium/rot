use std::collections::{HashMap, HashSet};

use crate::model::{CustomData, Database, Entry, Group, Meta, Uuid};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MergeReport {
    pub added: usize,
    pub updated: usize,
    pub moved: usize,
    pub deleted: usize,
    pub meta: bool,
}

struct Limits {
    items: i32,
    size: i64,
}

pub fn merge(target: &mut Database, source: &Database, _now: i64) -> MergeReport {
    let mut report = MergeReport::default();
    let target_deleted: HashMap<Uuid, i64> =
        target.deleted.iter().map(|d| (d.uuid, d.deleted)).collect();
    let source_deleted: HashMap<Uuid, i64> =
        source.deleted.iter().map(|d| (d.uuid, d.deleted)).collect();
    let mut groups = Vec::new();
    collect_groups(&source.root, None, &mut groups);
    let mut entries = Vec::new();
    collect_entries(&source.root, &mut entries);
    let present: HashSet<Uuid> = groups
        .iter()
        .map(|(_, g)| g.uuid)
        .chain(entries.iter().map(|(_, e)| e.uuid))
        .collect();
    let source_root = source.root.uuid;
    let target_root = target.root.uuid;
    let map = |id: Uuid| if id == source_root { target_root } else { id };
    let limits = Limits {
        items: target.meta.history_max_items,
        size: target.meta.history_max_size,
    };

    for d in &source.deleted {
        if present.contains(&d.uuid) {
            continue;
        }
        let stale = target
            .root
            .find_entry_mut(d.uuid)
            .is_some_and(|e| e.times.modified <= d.deleted);
        if stale && target.root.take_entry(d.uuid).is_some() {
            report.deleted += 1;
        }
    }

    for (parent, sg) in &groups {
        merge_group(target, sg, parent.map(map), &target_deleted, &mut report);
    }
    for (parent, se) in &entries {
        merge_entry(
            target,
            se,
            map(*parent),
            &target_deleted,
            &limits,
            &mut report,
        );
    }

    report.deleted += prune_groups(&mut target.root, &source_deleted, &present);
    union_deleted(target, source);
    report.meta = merge_meta(&mut target.meta, &source.meta);
    report
}

fn collect_groups<'a>(
    g: &'a Group,
    parent: Option<Uuid>,
    out: &mut Vec<(Option<Uuid>, &'a Group)>,
) {
    out.push((parent, g));
    for c in &g.groups {
        collect_groups(c, Some(g.uuid), out);
    }
}

fn collect_entries<'a>(g: &'a Group, out: &mut Vec<(Uuid, &'a Entry)>) {
    for e in &g.entries {
        out.push((g.uuid, e));
    }
    for c in &g.groups {
        collect_entries(c, out);
    }
}

fn parent_of(g: &Group, uuid: Uuid) -> Option<Uuid> {
    if g.groups.iter().any(|c| c.uuid == uuid) {
        return Some(g.uuid);
    }
    g.groups.iter().find_map(|c| parent_of(c, uuid))
}

fn take_group(g: &mut Group, uuid: Uuid) -> Option<Group> {
    if let Some(at) = g.groups.iter().position(|c| c.uuid == uuid) {
        return Some(g.groups.remove(at));
    }
    g.groups.iter_mut().find_map(|c| take_group(c, uuid))
}

fn copy_group(t: &mut Group, s: &Group) {
    t.name.clone_from(&s.name);
    t.notes.clone_from(&s.notes);
    t.icon = s.icon;
    t.custom_icon = s.custom_icon;
    t.default_sequence.clone_from(&s.default_sequence);
    t.enable_auto_type = s.enable_auto_type;
    t.enable_searching = s.enable_searching;
    t.tags.clone_from(&s.tags);
    t.previous_parent = s.previous_parent;
    t.custom_data.clone_from(&s.custom_data);
    let location = t.times.location_changed;
    t.times = s.times;
    t.times.location_changed = location;
}

fn merge_group(
    target: &mut Database,
    sg: &Group,
    parent: Option<Uuid>,
    deleted: &HashMap<Uuid, i64>,
    report: &mut MergeReport,
) {
    let Some(parent) = parent else {
        if sg.times.modified > target.root.times.modified {
            copy_group(&mut target.root, sg);
            report.updated += 1;
        }
        return;
    };
    let dest = if target.root.contains_group(parent) {
        parent
    } else {
        target.root.uuid
    };
    if let Some(current) = target.root.find_group(sg.uuid) {
        let newer_place = sg.times.location_changed > current.times.location_changed;
        let from = parent_of(&target.root, sg.uuid);
        let movable = newer_place && from != Some(dest) && !current.contains_group(dest);
        if movable && let Some(taken) = take_group(&mut target.root, sg.uuid) {
            if let Some(d) = target.root.find_group_mut(dest) {
                d.groups.push(taken);
            }
            report.moved += 1;
        }
        if let Some(tg) = target.root.find_group_mut(sg.uuid) {
            tg.times.location_changed = tg.times.location_changed.max(sg.times.location_changed);
            if sg.times.modified > tg.times.modified {
                copy_group(tg, sg);
                report.updated += 1;
            }
        }
        return;
    }
    if deleted
        .get(&sg.uuid)
        .is_some_and(|at| *at >= sg.times.modified)
    {
        return;
    }
    let shell = Group {
        groups: Vec::new(),
        entries: Vec::new(),
        ..sg.clone()
    };
    if let Some(d) = target.root.find_group_mut(dest) {
        d.groups.push(shell);
        report.added += 1;
    }
}

fn push_unique(history: &mut Vec<Entry>, mut e: Entry) {
    if history.iter().all(|h| h.times.modified != e.times.modified) {
        e.history.clear();
        history.push(e);
    }
}

fn merge_content(te: &mut Entry, se: &Entry) -> bool {
    let location = te.times.location_changed.max(se.times.location_changed);
    let changed = if se.times.modified > te.times.modified {
        let mut old = std::mem::replace(te, se.clone());
        for h in std::mem::take(&mut old.history) {
            push_unique(&mut te.history, h);
        }
        push_unique(&mut te.history, old);
        true
    } else {
        let before = te.history.len();
        for h in &se.history {
            push_unique(&mut te.history, h.clone());
        }
        if se.times.modified < te.times.modified {
            push_unique(&mut te.history, se.clone());
        }
        te.history.len() != before
    };
    te.times.location_changed = location;
    changed
}

fn merge_entry(
    target: &mut Database,
    se: &Entry,
    parent: Uuid,
    deleted: &HashMap<Uuid, i64>,
    limits: &Limits,
    report: &mut MergeReport,
) {
    let dest = if target.root.contains_group(parent) {
        parent
    } else {
        target.root.uuid
    };
    let Some(te) = target.root.find_entry_mut(se.uuid) else {
        if deleted
            .get(&se.uuid)
            .is_some_and(|at| *at >= se.times.modified)
        {
            return;
        }
        if let Some(d) = target.root.find_group_mut(dest) {
            d.entries.push(se.clone());
            report.added += 1;
        }
        return;
    };
    let newer_place = se.times.location_changed > te.times.location_changed;
    if merge_content(te, se) {
        te.prune_history(limits.items, limits.size);
        report.updated += 1;
    }
    if !newer_place {
        return;
    }
    let from = target
        .find_entry(se.uuid)
        .and_then(|(chain, _)| chain.last().map(|g| g.uuid));
    if from == Some(dest) {
        return;
    }
    if let Some((_, taken)) = target.root.take_entry(se.uuid)
        && let Some(d) = target.root.find_group_mut(dest)
    {
        d.entries.push(taken);
        report.moved += 1;
    }
}

fn prune_groups(g: &mut Group, deleted: &HashMap<Uuid, i64>, present: &HashSet<Uuid>) -> usize {
    let mut removed = 0;
    for c in &mut g.groups {
        removed += prune_groups(c, deleted, present);
    }
    let before = g.groups.len();
    g.groups.retain(|c| {
        !(c.groups.is_empty()
            && c.entries.is_empty()
            && !present.contains(&c.uuid)
            && deleted
                .get(&c.uuid)
                .is_some_and(|at| *at >= c.times.modified))
    });
    removed + before - g.groups.len()
}

fn union_deleted(target: &mut Database, source: &Database) {
    let mut index: HashMap<Uuid, usize> = target
        .deleted
        .iter()
        .enumerate()
        .map(|(i, d)| (d.uuid, i))
        .collect();
    for d in &source.deleted {
        match index.get(&d.uuid).and_then(|i| target.deleted.get_mut(*i)) {
            Some(own) => own.deleted = own.deleted.max(d.deleted),
            None => {
                index.insert(d.uuid, target.deleted.len());
                target.deleted.push(*d);
            }
        }
    }
}

fn merge_custom_data(t: &mut CustomData, s: &CustomData) -> bool {
    let mut changed = false;
    for (key, item) in s {
        match t.iter_mut().find(|(k, _)| k == key) {
            Some((_, own)) => {
                if item.modified > own.modified {
                    own.clone_from(item);
                    changed = true;
                }
            }
            None => {
                t.push((key.clone(), item.clone()));
                changed = true;
            }
        }
    }
    changed
}

fn merge_meta(t: &mut Meta, s: &Meta) -> bool {
    let mut changed = false;
    if s.name_changed > t.name_changed {
        t.name.clone_from(&s.name);
        t.name_changed = s.name_changed;
        changed = true;
    }
    if s.description_changed > t.description_changed {
        t.description.clone_from(&s.description);
        t.description_changed = s.description_changed;
        changed = true;
    }
    if s.default_username_changed > t.default_username_changed {
        t.default_username.clone_from(&s.default_username);
        t.default_username_changed = s.default_username_changed;
        changed = true;
    }
    if s.entry_templates_group_changed > t.entry_templates_group_changed {
        t.entry_templates_group = s.entry_templates_group;
        t.entry_templates_group_changed = s.entry_templates_group_changed;
        changed = true;
    }
    if s.recycle_bin_changed > t.recycle_bin_changed {
        t.recycle_bin = s.recycle_bin;
        t.recycle_bin_enabled = s.recycle_bin_enabled;
        t.recycle_bin_changed = s.recycle_bin_changed;
        changed = true;
    }
    if s.settings_changed > t.settings_changed {
        t.maintenance_history_days = s.maintenance_history_days;
        t.color.clone_from(&s.color);
        t.memory_protection = s.memory_protection;
        t.history_max_items = s.history_max_items;
        t.history_max_size = s.history_max_size;
        t.master_key_change_rec = s.master_key_change_rec;
        t.master_key_change_force = s.master_key_change_force;
        t.master_key_change_force_once = s.master_key_change_force_once;
        t.settings_changed = s.settings_changed;
        changed = true;
    }
    for icon in &s.custom_icons {
        match t.custom_icons.iter_mut().find(|i| i.uuid == icon.uuid) {
            Some(own) => {
                if icon.modified > own.modified {
                    own.clone_from(icon);
                    changed = true;
                }
            }
            None => {
                t.custom_icons.push(icon.clone());
                changed = true;
            }
        }
    }
    if merge_custom_data(&mut t.custom_data, &s.custom_data) {
        changed = true;
    }
    changed
}
