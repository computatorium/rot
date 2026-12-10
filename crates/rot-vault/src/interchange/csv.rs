use rot_kdbx::Value;
use rot_sys::secret::Secret;

use super::{Record, text_of};
use crate::edit::EntryDraft;
use crate::error::{Result, VaultError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Column {
    Skip,
    Title,
    Username,
    Password,
    Url,
    Notes,
    Totp,
    Folder,
    Tags,
    Favourite,
    Fields,
    Custom(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub header: bool,
    pub columns: Vec<Column>,
}

impl Column {
    pub fn named(name: &str) -> Option<Column> {
        Some(match name.trim().to_lowercase().as_str() {
            "title" | "name" | "account" | "entry" => Column::Title,
            "username" | "user" | "user name" | "login_username" | "login name" => Column::Username,
            "password" | "pass" | "login_password" => Column::Password,
            "url" | "uri" | "website" | "web site" | "login_uri" => Column::Url,
            "notes" | "note" | "comments" | "comment" | "extra" => Column::Notes,
            "totp" | "otp" | "otpauth" | "login_totp" | "one-time password" => Column::Totp,
            "group" | "folder" | "grouping" => Column::Folder,
            "tags" | "tag" => Column::Tags,
            "favorite" | "favourite" | "fav" => Column::Favourite,
            "fields" => Column::Fields,
            "skip" | "-" | "ignore" => Column::Skip,
            _ => return None,
        })
    }
}

impl Mapping {
    pub fn parse(spec: &str, header: bool) -> Result<Mapping> {
        let mut columns = Vec::new();
        for token in spec.split(',') {
            let token = token.trim();
            let column = match token.split_once(':') {
                Some((kind, name)) if kind.trim().eq_ignore_ascii_case("field") => {
                    let name = name.trim();
                    if name.is_empty() {
                        return Err(VaultError::Invalid("a field column needs a name".into()));
                    }
                    Column::Custom(name.to_string())
                }
                _ if token.is_empty() => Column::Skip,
                _ => Column::named(token)
                    .ok_or_else(|| VaultError::Invalid(format!("unknown column {token:?}")))?,
            };
            columns.push(column);
        }
        if !columns.iter().any(|c| matches!(c, Column::Password)) {
            return Err(VaultError::Invalid(
                "the column mapping needs a password column".into(),
            ));
        }
        Ok(Mapping { header, columns })
    }
}

pub(crate) fn records(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            other => field.push(other),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

pub(crate) fn push_row(out: &mut String, cells: &[&str]) {
    for (i, cell) in cells.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if cell.contains([',', '"', '\n', '\r']) {
            out.push('"');
            out.push_str(&cell.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(cell);
        }
    }
    out.push('\n');
}

fn truthy(text: &str) -> bool {
    matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "y" | "x"
    )
}

fn folder_of(text: &str, strip_root: bool) -> Vec<String> {
    let mut parts: Vec<String> = text
        .split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    if strip_root && parts.first().is_some_and(|p| p == "Root") {
        parts.remove(0);
    }
    parts
}

fn build(rows: &[Vec<String>], columns: &[Column], strip_root: bool) -> Vec<Record> {
    let mut out = Vec::new();
    for row in rows {
        if row.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let mut draft = EntryDraft::default();
        let mut folder = Vec::new();
        let mut urls: Vec<String> = Vec::new();
        for (cell, column) in row.iter().zip(columns) {
            let text = cell.trim();
            if text.is_empty() {
                continue;
            }
            match column {
                Column::Skip => {}
                Column::Title if draft.title.is_empty() => draft.title = text.to_string(),
                Column::Username if draft.username.is_empty() => {
                    draft.username = text.to_string();
                }
                Column::Password if draft.password.is_empty() => {
                    draft.password = Secret::new(cell.clone());
                }
                Column::Url => urls.extend(
                    text.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_string),
                ),
                Column::Notes if draft.notes.is_empty() => draft.notes = cell.clone(),
                Column::Notes => {
                    draft.notes.push('\n');
                    draft.notes.push_str(cell);
                }
                Column::Totp if draft.otp.is_none() => {
                    draft.otp = Some(Secret::new(text.to_string()));
                }
                Column::Folder => folder = folder_of(text, strip_root),
                Column::Tags => draft.tags.extend(
                    text.split([',', ';'])
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .map(str::to_string),
                ),
                Column::Favourite => draft.favourite |= truthy(text),
                Column::Fields => {
                    for line in text.lines() {
                        if let Some((name, value)) = line.split_once(':')
                            && !name.trim().is_empty()
                            && !value.trim().is_empty()
                        {
                            draft.custom.push((
                                name.trim().to_string(),
                                Value::Plain(value.trim().to_string()),
                            ));
                        }
                    }
                }
                Column::Custom(name) => draft
                    .custom
                    .push((name.clone(), Value::Plain(text.to_string()))),
                Column::Title | Column::Username | Column::Password | Column::Totp => {}
            }
        }
        let mut urls = urls.into_iter();
        draft.url = urls.next().unwrap_or_default();
        for (n, extra) in urls.enumerate() {
            draft
                .custom
                .push((format!("URL {}", n + 2), Value::Plain(extra)));
        }
        out.push(Record::new(folder, draft));
    }
    out
}

pub(crate) fn headed(bytes: &[u8], strip_root: bool) -> Result<Vec<Record>> {
    let text = text_of(bytes)?;
    let mut rows = records(&text).into_iter();
    let header = rows
        .next()
        .ok_or_else(|| VaultError::Invalid("the file is empty".into()))?;
    let columns: Vec<Column> = header
        .iter()
        .map(|h| Column::named(h).unwrap_or(Column::Skip))
        .collect();
    if !columns.iter().any(|c| matches!(c, Column::Password)) {
        return Err(VaultError::Invalid(
            "no password column was found in the header".into(),
        ));
    }
    let rows: Vec<Vec<String>> = rows.collect();
    Ok(build(&rows, &columns, strip_root))
}

pub(crate) fn mapped(bytes: &[u8], mapping: &Mapping) -> Result<Vec<Record>> {
    let text = text_of(bytes)?;
    let rows: Vec<Vec<String>> = records(&text)
        .into_iter()
        .skip(usize::from(mapping.header))
        .collect();
    Ok(build(&rows, &mapping.columns, false))
}
