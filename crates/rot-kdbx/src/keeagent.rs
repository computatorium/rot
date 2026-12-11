use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::xml::dom::{self, Node};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    Attachment(String),
    File(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub allow_use: bool,
    pub add_at_open: bool,
    pub remove_at_close: bool,
    pub confirm: bool,
    pub lifetime: Option<u32>,
    pub save_to_temp_file: bool,
    pub location: Location,
}

fn flag(n: &Node, name: &str) -> bool {
    n.child_text(name)
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("true"))
}

fn boolean(name: &str, v: bool) -> Node {
    Node::with_text(name, if v { "true" } else { "false" })
}

pub fn parse(bytes: &[u8]) -> Result<Settings> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let root = dom::parse(bytes)?;
    if root.name != "EntrySettings" {
        return Err(Error::Corrupt("not a KeeAgent settings document"));
    }
    let place = root.first("Location");
    let text = |name: &str| {
        place
            .and_then(|p| p.child_text(name))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let location = if text("SelectedType").eq_ignore_ascii_case("file") {
        Location::File(text("FileName"))
    } else {
        Location::Attachment(text("AttachmentName"))
    };
    let seconds = root
        .child_text("LifetimeConstraintDuration")
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
    Ok(Settings {
        allow_use: flag(&root, "AllowUseOfSshKey"),
        add_at_open: flag(&root, "AddAtDatabaseOpen"),
        remove_at_close: flag(&root, "RemoveAtDatabaseClose"),
        confirm: flag(&root, "UseConfirmConstraintWhenAdding"),
        lifetime: flag(&root, "UseLifetimeConstraintWhenAdding").then_some(seconds),
        save_to_temp_file: place.is_some_and(|p| flag(p, "SaveAttachmentToTempFile")),
        location,
    })
}

pub fn write(settings: &Settings) -> Zeroizing<Vec<u8>> {
    let mut root = Node::new("EntrySettings");
    root.set_attr("xmlns:xsi", "http://www.w3.org/2001/XMLSchema-instance");
    root.set_attr("xmlns:xsd", "http://www.w3.org/2001/XMLSchema");
    root.push(boolean("AllowUseOfSshKey", settings.allow_use));
    root.push(boolean("AddAtDatabaseOpen", settings.add_at_open));
    root.push(boolean("RemoveAtDatabaseClose", settings.remove_at_close));
    root.push(boolean("UseConfirmConstraintWhenAdding", settings.confirm));
    root.push(boolean(
        "UseLifetimeConstraintWhenAdding",
        settings.lifetime.is_some(),
    ));
    root.push(Node::with_text(
        "LifetimeConstraintDuration",
        settings.lifetime.unwrap_or(600).to_string(),
    ));
    let (kind, attachment, file) = match &settings.location {
        Location::Attachment(name) => ("attachment", name.as_str(), ""),
        Location::File(path) => ("file", "", path.as_str()),
    };
    let mut place = Node::new("Location");
    place.push(Node::with_text("SelectedType", kind));
    place.push(Node::with_text("AttachmentName", attachment));
    place.push(boolean(
        "SaveAttachmentToTempFile",
        settings.save_to_temp_file,
    ));
    place.push(Node::with_text("FileName", file));
    root.push(place);
    let mut out = Zeroizing::new(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n".to_vec());
    dom::serialize_into(&root, &mut out);
    out
}
