use rot_kdbx::{Group, Uuid};

use crate::error::{Result, VaultError};

pub fn escape(name: &str) -> String {
    name.replace('\\', "\\\\").replace('/', "\\/")
}

pub fn group_path(chain: &[String]) -> String {
    chain
        .iter()
        .map(|n| escape(n))
        .collect::<Vec<_>>()
        .join("/")
}

pub fn path_of(chain: &[String], title: &str) -> String {
    if chain.is_empty() {
        escape(title)
    } else {
        format!("{}/{}", group_path(chain), escape(title))
    }
}

pub fn split(path: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for c in path.chars() {
        if escaped {
            current.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '/' {
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if escaped {
        current.push('\\');
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

pub(crate) fn chain_names(chain: &[&Group]) -> Vec<String> {
    chain.iter().skip(1).map(|g| g.name.clone()).collect()
}

pub fn find_group<'a>(root: &'a Group, names: &[String]) -> Option<&'a Group> {
    let mut group = root;
    for name in names {
        group = group.groups.iter().find(|g| g.name == *name)?;
    }
    Some(group)
}

pub(crate) fn ensure_group(root: &mut Group, names: &[String], now: i64) -> Result<Uuid> {
    let mut group = root;
    for name in names {
        let at = match group.groups.iter().position(|g| g.name == *name) {
            Some(at) => at,
            None => {
                group.groups.push(Group::new(name.clone(), now)?);
                group.groups.len() - 1
            }
        };
        group = group
            .groups
            .get_mut(at)
            .ok_or_else(|| VaultError::NoGroup(name.clone()))?;
    }
    Ok(group.uuid)
}

pub fn id_hex(id: Uuid) -> String {
    id.0.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn parse_id(text: &str) -> Option<Uuid> {
    let text = text.trim();
    if text.len() != 32 || !text.is_ascii() {
        return None;
    }
    let mut bytes = [0u8; 16];
    for (i, slot) in bytes.iter_mut().enumerate() {
        *slot = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(Uuid(bytes))
}

pub(crate) fn take_group(parent: &mut Group, uuid: Uuid) -> Option<Group> {
    if let Some(at) = parent.groups.iter().position(|g| g.uuid == uuid) {
        return Some(parent.groups.remove(at));
    }
    parent.groups.iter_mut().find_map(|g| take_group(g, uuid))
}
