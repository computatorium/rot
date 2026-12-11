use rot_kdbx::{CustomData, CustomItem};
use rot_sys::secret::Secret;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

pub const KEY: &str = "rot.secrets.generator.history";

#[derive(Clone, Debug)]
pub struct Item {
    pub secret: Secret,
    pub bits: f64,
    pub preset: String,
    pub at: i64,
}

#[derive(Serialize, Deserialize)]
struct Row {
    secret: String,
    bits: f64,
    preset: String,
    at: i64,
}

impl Drop for Row {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

fn rows(data: &CustomData) -> Vec<Row> {
    data.iter()
        .find(|(k, _)| k == KEY)
        .and_then(|(_, item)| serde_json::from_str(&item.value).ok())
        .unwrap_or_default()
}

fn store(data: &mut CustomData, rows: &[Row], at: i64) {
    data.retain(|(k, _)| k != KEY);
    if rows.is_empty() {
        return;
    }
    if let Ok(value) = serde_json::to_string(rows) {
        data.push((
            KEY.to_string(),
            CustomItem {
                value: value.into(),
                modified: Some(at),
            },
        ));
    }
}

pub(crate) fn list(data: &CustomData) -> Vec<Item> {
    rows(data)
        .iter()
        .map(|r| Item {
            secret: Secret::new(r.secret.clone()),
            bits: r.bits,
            preset: r.preset.clone(),
            at: r.at,
        })
        .collect()
}

pub(crate) fn push(data: &mut CustomData, item: &Item, cap: usize, at: i64) {
    let mut kept = rows(data);
    kept.insert(
        0,
        Row {
            secret: item.secret.expose().to_string(),
            bits: item.bits,
            preset: item.preset.clone(),
            at: item.at,
        },
    );
    kept.truncate(cap);
    store(data, &kept, at);
}

pub(crate) fn clear(data: &mut CustomData) {
    data.retain(|(k, _)| k != KEY);
}
