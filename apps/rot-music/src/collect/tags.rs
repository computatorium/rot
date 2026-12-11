use std::fs::File;
use std::path::{Path, PathBuf};

use lofty::TextEncoding;
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::id3::v2::{Frame, FrameId, Id3v2Tag, PopularimeterFrame, TextInformationFrame};
use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::{OpusFile, VorbisComments, VorbisFile};
use lofty::probe::Probe;
use lofty::tag::Accessor;

use crate::field::Field;
use crate::library::MULTI;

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

pub const MULTI_FIELDS: [Field; 4] = [
    Field::Artist,
    Field::AlbumArtist,
    Field::Genre,
    Field::Composer,
];

const RATING_SCALE: u32 = 10;
const POPM_EMAIL: &str = "rot@localhost";
const POPM_SCALE: u32 = 255;
const ITUNES: &str = "com.apple.iTunes";
const RATING_NAME: &str = "RATING";

#[derive(Debug, thiserror::Error)]
pub enum TagError {
    #[error("{0}")]
    Lofty(#[from] lofty::error::LoftyError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("tags in this format cannot be edited safely")]
    Unsupported,
    #[error("the written file did not read back correctly")]
    Verify,
}

pub fn values(field: Field, text: &str) -> Vec<String> {
    if MULTI_FIELDS.contains(&field) {
        text.split(MULTI)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        let t = text.trim();
        if t.is_empty() {
            Vec::new()
        } else {
            vec![t.to_owned()]
        }
    }
}

fn number(text: &str) -> Option<u32> {
    text.trim().parse::<u32>().ok().filter(|n| *n > 0)
}

fn id3_frame(field: Field) -> Option<&'static str> {
    Some(match field {
        Field::Title => "TIT2",
        Field::Artist => "TPE1",
        Field::AlbumArtist => "TPE2",
        Field::Album => "TALB",
        Field::Genre => "TCON",
        Field::Composer => "TCOM",
        Field::Year => "TDRC",
        Field::Track => "TRCK",
        Field::Disc => "TPOS",
        _ => return None,
    })
}

fn vorbis_key(field: Field) -> Option<&'static str> {
    Some(match field {
        Field::Title => "TITLE",
        Field::Artist => "ARTIST",
        Field::AlbumArtist => "ALBUMARTIST",
        Field::Album => "ALBUM",
        Field::Genre => "GENRE",
        Field::Composer => "COMPOSER",
        Field::Year => "DATE",
        Field::Track => "TRACKNUMBER",
        Field::Disc => "DISCNUMBER",
        Field::Comment => "COMMENT",
        _ => return None,
    })
}

fn mp4_ident(field: Field) -> Option<AtomIdent<'static>> {
    let four = |a: u8, b: u8, c: u8| AtomIdent::Fourcc([0xA9, a, b, c]);
    Some(match field {
        Field::Title => four(b'n', b'a', b'm'),
        Field::Artist => four(b'A', b'R', b'T'),
        Field::AlbumArtist => AtomIdent::Fourcc(*b"aART"),
        Field::Album => four(b'a', b'l', b'b'),
        Field::Genre => four(b'g', b'e', b'n'),
        Field::Composer => four(b'w', b'r', b't'),
        Field::Comment => four(b'c', b'm', b't'),
        _ => return None,
    })
}

fn edit_id3(tag: &mut Id3v2Tag, changes: &[(Field, String)], rating: Option<u32>) {
    for (field, text) in changes {
        let vals = values(*field, text);
        if let Some(id) = id3_frame(*field) {
            let fid = FrameId::Valid(std::borrow::Cow::Borrowed(id));
            let removed: Vec<_> = tag.remove(&fid).collect();
            drop(removed);
            let value = match field {
                Field::Year | Field::Track | Field::Disc => number(text).map(|n| n.to_string()),
                _ => (!vals.is_empty()).then(|| vals.join("\0")),
            };
            if let Some(v) = value {
                tag.insert(Frame::Text(TextInformationFrame::new(
                    fid,
                    TextEncoding::UTF8,
                    v,
                )));
            }
        } else if *field == Field::Comment {
            match vals.first() {
                Some(v) => tag.set_comment(v.clone()),
                None => tag.remove_comment(),
            }
        }
    }
    if let Some(r) = rating {
        let fid = FrameId::Valid(std::borrow::Cow::Borrowed("POPM"));
        let existing: Vec<_> = tag.remove(&fid).collect();
        let (email, counter) = existing
            .iter()
            .find_map(|f| match f {
                Frame::Popularimeter(p) => Some((p.email.clone(), p.counter)),
                _ => None,
            })
            .unwrap_or_else(|| (POPM_EMAIL.to_owned(), 0));
        if r > 0 {
            let scaled = (r * POPM_SCALE / RATING_SCALE).clamp(1, 255) as u8;
            tag.insert(Frame::Popularimeter(PopularimeterFrame::new(
                email, scaled, counter,
            )));
        }
    }
}

fn edit_vorbis(tag: &mut VorbisComments, changes: &[(Field, String)], rating: Option<u32>) {
    for (field, text) in changes {
        let Some(key) = vorbis_key(*field) else {
            continue;
        };
        let removed: Vec<_> = tag.remove(key).collect();
        drop(removed);
        let vals = match field {
            Field::Year | Field::Track | Field::Disc => {
                number(text).map(|n| n.to_string()).into_iter().collect()
            }
            _ => values(*field, text),
        };
        for v in vals {
            tag.push(key.to_owned(), v);
        }
    }
    if let Some(r) = rating {
        let removed: Vec<_> = tag.remove(RATING_NAME).collect();
        drop(removed);
        if r > 0 {
            tag.push(RATING_NAME.to_owned(), (r * RATING_SCALE).to_string());
        }
    }
}

fn edit_mp4(tag: &mut Ilst, changes: &[(Field, String)], rating: Option<u32>) {
    for (field, text) in changes {
        let n = number(text);
        match field {
            Field::Year => match n {
                Some(v) => tag.set_year(v),
                None => tag.remove_year(),
            },
            Field::Track => match n {
                Some(v) => tag.set_track(v),
                None => tag.remove_track(),
            },
            Field::Disc => match n {
                Some(v) => tag.set_disk(v),
                None => tag.remove_disk(),
            },
            f => {
                let Some(ident) = mp4_ident(*f) else { continue };
                let removed: Vec<_> = tag.remove(&ident).collect();
                drop(removed);
                let data: Vec<AtomData> =
                    values(*f, text).into_iter().map(AtomData::UTF8).collect();
                if let Some(atom) = Atom::from_collection(ident, data) {
                    tag.insert(atom);
                }
            }
        }
    }
    if let Some(r) = rating {
        let ident = AtomIdent::Freeform {
            mean: ITUNES.into(),
            name: RATING_NAME.into(),
        };
        let removed: Vec<_> = tag.remove(&ident).collect();
        drop(removed);
        if r > 0
            && let Some(atom) =
                Atom::from_collection(ident, vec![AtomData::UTF8((r * RATING_SCALE).to_string())])
        {
            tag.insert(atom);
        }
    }
}

fn temp_beside(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.rot-tags"))
}

fn edit(
    copy: &Path,
    kind: FileType,
    changes: &[(Field, String)],
    rating: Option<u32>,
) -> Result<(), TagError> {
    let mut f = File::options().read(true).write(true).open(copy)?;
    let opts = ParseOptions::new();
    let write = WriteOptions::default();
    match kind {
        FileType::Mpeg => {
            let mut file = MpegFile::read_from(&mut f, opts)?;
            let mut tag = file.id3v2().cloned().unwrap_or_default();
            edit_id3(&mut tag, changes, rating);
            file.set_id3v2(tag);
            file.save_to(&mut f, write)?;
        }
        FileType::Flac => {
            let mut file = FlacFile::read_from(&mut f, opts)?;
            let mut tag = file.vorbis_comments().cloned().unwrap_or_default();
            edit_vorbis(&mut tag, changes, rating);
            file.set_vorbis_comments(tag);
            file.save_to(&mut f, write)?;
        }
        FileType::Vorbis => {
            let mut file = VorbisFile::read_from(&mut f, opts)?;
            edit_vorbis(file.vorbis_comments_mut(), changes, rating);
            file.save_to(&mut f, write)?;
        }
        FileType::Opus => {
            let mut file = OpusFile::read_from(&mut f, opts)?;
            edit_vorbis(file.vorbis_comments_mut(), changes, rating);
            file.save_to(&mut f, write)?;
        }
        FileType::Mp4 => {
            let mut file = Mp4File::read_from(&mut f, opts)?;
            let mut tag = file.ilst().cloned().unwrap_or_default();
            edit_mp4(&mut tag, changes, rating);
            file.set_ilst(tag);
            file.save_to(&mut f, write)?;
        }
        _ => return Err(TagError::Unsupported),
    }
    Ok(())
}

fn verify(copy: &Path, changes: &[(Field, String)]) -> Result<(), TagError> {
    let tagged = lofty::read_from_path(copy).map_err(|_| TagError::Verify)?;
    let Some(tag) = tagged.primary_tag() else {
        return Err(TagError::Verify);
    };
    for (field, text) in changes {
        let wanted = values(*field, text);
        let ok = match field {
            Field::Title => {
                tag.title().as_deref().unwrap_or_default()
                    == wanted.first().map_or("", String::as_str)
            }
            Field::Album => {
                tag.album().as_deref().unwrap_or_default()
                    == wanted.first().map_or("", String::as_str)
            }
            _ => true,
        };
        if !ok {
            return Err(TagError::Verify);
        }
    }
    Ok(())
}

pub fn write(
    path: &Path,
    changes: &[(Field, String)],
    rating: Option<u32>,
) -> Result<(), TagError> {
    let kind = Probe::open(path)?
        .guess_file_type()?
        .file_type()
        .ok_or(TagError::Unsupported)?;
    let copy = temp_beside(path);
    std::fs::copy(path, &copy)?;
    let result = edit(&copy, kind, changes, rating)
        .and_then(|()| verify(&copy, changes))
        .and_then(|()| {
            File::open(&copy)?.sync_all()?;
            std::fs::rename(&copy, path).map_err(TagError::from)
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&copy);
    }
    result
}
