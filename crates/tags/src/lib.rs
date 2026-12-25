//! Reads the tags and technical details of audio files, and changes the tags.
//!
//! FLAC, Opus, Vorbis and Speex files all use the same kind of comments, which we
//! read and write on our own. [lofty](https://docs.rs/lofty) skips damaged ones
//! without saying so, and rewriting would then lose them. It takes care of the other
//! formats, and there we check its work.
//!
//! In those, tags get the names they would have in FLAC, see `names.rs`. Things that
//! have none are left out when reading, and stay in the file when writing.
#![forbid(unsafe_code)]

use std::io::{self, BufReader, Cursor, Read, Seek};

use recension_core::tags::{Entry, Tags};
use recension_core::track::Audio;

mod comments;
pub mod flac;
mod id3;
mod mp4;
mod names;
mod ogg;
mod other;

/// What we learn from an audio file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contents {
    /// What the file says about its sound.
    pub audio: Audio,
    /// The tags, in their original order.
    pub tags: Tags,
}

/// Why a file couldn't be read or changed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file system reported a problem.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The file starts like FLAC, but isn't valid.
    #[error("damaged FLAC file: {0}")]
    Flac(#[from] flac::Damage),
    /// lofty couldn't make sense of the file.
    #[error("damaged file: {0}")]
    Other(#[from] lofty::error::FileParseError),
    /// The pages of an Ogg file aren't right.
    #[error("damaged Ogg file: {0}")]
    Ogg(#[from] ogg_pager::PageError),
    /// lofty couldn't write the tags.
    #[error("the tags can't be written: {0}")]
    Write(#[from] lofty::error::FileEncodingError),
    /// lofty couldn't put the tags together.
    #[error("the tags can't be written: {0}")]
    Encode(#[from] lofty::error::TagEncodingError),
    /// The format has no way to store this tag.
    #[error("this kind of file can't hold the tag {0} the way it is")]
    Lost(String),
    /// It's something we don't support.
    #[error("{0}")]
    Unsupported(&'static str),
}

/// Reads any audio file. The content decides the format, not the file's name.
///
/// This only reads metadata, so damage to the sound itself goes unnoticed.
///
/// # Errors
///
/// If the file can't be read, is damaged, or isn't in a supported format.
pub fn read<R: Read + Seek>(mut file: R) -> Result<Contents, Error> {
    let size = file.seek(io::SeekFrom::End(0))?;
    file.rewind()?;
    let mut file = BufReader::new(file);

    if let Some(contents) = flac::read(&mut file, size)? {
        return Ok(contents);
    }
    file.rewind()?;
    other::read(file)
}

/// Reads the picture inside of any audio file: the front cover, or else the
/// first one. This returns the content of an image file, in whatever format.
///
/// # Errors
///
/// If the file can't be read, is damaged, or isn't in a supported format.
pub fn read_cover<R: Read + Seek>(file: R) -> Result<Option<Vec<u8>>, Error> {
    let mut file = BufReader::new(file);
    if let Some(cover) = flac::read_cover(&mut file)? {
        return Ok(cover);
    }
    file.rewind()?;
    other::read_cover(file)
}

/// Replaces the tags of an audio file, and returns the new file.
///
/// The sound stays the same to the last byte, and so do pictures and anything else that
/// [`read`] doesn't report. Works for FLAC, MP3, AAC, Opus, Vorbis and Speex.
///
/// In FLAC files, this also removes ID3 tags, which don't belong there. Their pictures
/// become proper ones, but their fields get lost unless `tags` includes [`stray_tags`].
///
/// # Errors
///
/// If the file is damaged, in another format, or can't store `tags` without losing
/// something.
pub fn retag(file: &[u8], tags: &Tags) -> Result<Vec<u8>, Error> {
    let new = match flac::retag(file, tags)? {
        Some(new) => new,
        None => other::retag(file, tags)?,
    };
    let after = read(Cursor::new(&new))?.tags;
    for entry in tags.entries().iter().chain(after.entries()) {
        let lost = match entry {
            Entry::Field { name, .. } if tags.named(name).eq(after.named(name)) => continue,
            Entry::Malformed(_) if after.entries().contains(entry) => continue,
            Entry::Field { name, .. } => name.to_string(),
            Entry::Malformed(bytes) => bytes.escape_ascii().to_string(),
        };
        return Err(Error::Lost(lost));
    }
    Ok(new)
}

/// Gives a new FLAC file the tags and pictures of the song that it was made from, which can
/// have any format that [`read`] knows. Returns the finished file.
///
/// Tags that are only in the ID3 tags of a FLAC file become proper ones. What describes the
/// old sound, like the table for seeking, stays behind. So does what [`read`] doesn't
/// report about files that aren't FLAC, because FLAC has no names for it.
///
/// # Errors
///
/// If something in the old file is damaged or can't be kept.
pub fn move_tags(old: &[u8], new: &[u8]) -> Result<Vec<u8>, Error> {
    let mut tags = read(Cursor::new(old))?.tags;
    for entry in stray_tags(old)?.entries() {
        if let Entry::Field { name, value } = entry {
            tags.push(name.clone(), value.clone());
        }
    }
    retag(&flac::move_metadata(old, new)?, &tags)
}

/// The tags of a FLAC file that are only in its ID3 tags, where most programs don't look.
///
/// # Errors
///
/// If the ID3 tag is damaged.
pub fn stray_tags(file: &[u8]) -> Result<Tags, Error> {
    let Some(contents) = flac::read(&mut BufReader::new(Cursor::new(file)), file.len() as u64)?
    else {
        return Ok(Tags::default());
    };
    Ok(id3::stray(file)?.missing_from(&contents.tags))
}
