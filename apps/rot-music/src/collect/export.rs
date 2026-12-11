use serde_json::{Map, Value};

use crate::field::Field;
use crate::library::{Library, TrackId};

fn quote(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

pub fn csv(lib: &Library, ids: &[u32], fields: &[Field]) -> String {
    let mut out = fields
        .iter()
        .map(|f| quote(f.info().title))
        .collect::<Vec<_>>()
        .join(",");
    out.push('\n');
    for id in ids {
        let Some(t) = lib.track(TrackId(*id)) else {
            continue;
        };
        let row: Vec<String> = fields.iter().map(|f| quote(&f.text(&t))).collect();
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

pub fn json(lib: &Library, ids: &[u32], fields: &[Field]) -> String {
    let rows: Vec<Value> = ids
        .iter()
        .filter_map(|id| lib.track(TrackId(*id)))
        .map(|t| {
            let mut m = Map::new();
            for f in fields {
                m.insert(
                    f.info().key.to_owned(),
                    Value::String(f.text(&t).into_owned()),
                );
            }
            Value::Object(m)
        })
        .collect();
    serde_json::to_string_pretty(&rows).unwrap_or_default()
}
