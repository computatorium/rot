use std::path::Path;

use lofty::config::WriteOptions;
use lofty::file::TaggedFileExt;
use lofty::tag::{Accessor, ItemKey, ItemValue, Tag, TagExt, TagItem};

use super::template::Template;
use crate::field::Field;
use crate::library::Track;

pub const WRITABLE: [Field; 10] = [
    Field::Title,
    Field::Artist,
    Field::AlbumArtist,
    Field::Album,
    Field::Genre,
    Field::Composer,
    Field::Year,
    Field::Track,
    Field::Disc,
    Field::Comment,
];

const RATING_KEY: &str = "RATING";
const RATING_SCALE: u32 = 10;

#[derive(Debug, thiserror::Error)]
pub enum TagError {
    #[error("{0}")]
    Lofty(#[from] lofty::error::LoftyError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug)]
pub struct Edit {
    pub field: Field,
    pub template: Template,
}

pub fn compute(edits: &[Edit], t: &Track<'_>) -> Vec<(Field, String)> {
    edits
        .iter()
        .map(|e| (e.field, e.template.apply(t)))
        .collect()
}

fn text_key(f: Field) -> Option<ItemKey> {
    match f {
        Field::Title => Some(ItemKey::TrackTitle),
        Field::Artist => Some(ItemKey::TrackArtist),
        Field::AlbumArtist => Some(ItemKey::AlbumArtist),
        Field::Album => Some(ItemKey::AlbumTitle),
        Field::Genre => Some(ItemKey::Genre),
        Field::Composer => Some(ItemKey::Composer),
        Field::Comment => Some(ItemKey::Comment),
        _ => None,
    }
}

fn set_text(tag: &mut Tag, key: ItemKey, value: &str) {
    tag.remove_key(&key);
    for v in value.split("; ").map(str::trim).filter(|v| !v.is_empty()) {
        tag.push(TagItem::new(key.clone(), ItemValue::Text(v.to_owned())));
    }
}

fn set_number(tag: &mut Tag, field: Field, value: &str) {
    let n = value.trim().parse::<u32>().ok().filter(|n| *n > 0);
    match (field, n) {
        (Field::Year, Some(n)) => tag.set_year(n),
        (Field::Year, None) => tag.remove_year(),
        (Field::Track, Some(n)) => tag.set_track(n),
        (Field::Track, None) => tag.remove_track(),
        (Field::Disc, Some(n)) => tag.set_disk(n),
        (Field::Disc, None) => tag.remove_disk(),
        _ => {}
    }
}

pub fn write(
    path: &Path,
    changes: &[(Field, String)],
    rating: Option<u32>,
) -> Result<(), TagError> {
    let mut tagged = lofty::read_from_path(path)?;
    let kind = tagged.primary_tag_type();
    if tagged.primary_tag().is_none() {
        tagged.insert_tag(Tag::new(kind));
    }
    let Some(tag) = tagged.primary_tag_mut() else {
        return Ok(());
    };
    for (field, value) in changes {
        match text_key(*field) {
            Some(key) => set_text(tag, key, value),
            None => set_number(tag, *field, value),
        }
    }
    if let Some(r) = rating {
        let key = ItemKey::Unknown(RATING_KEY.to_owned());
        tag.remove_key(&key);
        if r > 0 {
            tag.push(TagItem::new(
                key,
                ItemValue::Text((r * RATING_SCALE).to_string()),
            ));
        }
    }
    tag.save_to_path(path, WriteOptions::default())?;
    Ok(())
}
