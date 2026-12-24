//! Reads the tags and technical details of audio files.
//!
//! FLAC has its own reader, [`flac`]. Everything else goes through
//! [lofty](https://docs.rs/lofty). The difference matters because the library is
//! FLAC, and those are the files whose tags we will rewrite one day. lofty skips
//! damaged comments without saying so, and rewriting would then lose them.
//!
//! In other formats, tags get the names they would have in FLAC. Tags without
//! such a name are left out, except in Opus, Vorbis and Speex files, which use
//! the same names anyway.
#![forbid(unsafe_code)]

use std::io::{self, BufReader, Read, Seek};

use recension_core::tags::Tags;
use recension_core::track::Audio;

pub mod flac;
mod other;

/// What we learn from an audio file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contents {
    /// What the file says about its sound.
    pub audio: Audio,
    /// The tags, in their original order.
    pub tags: Tags,
}

/// Why a file couldn't be read.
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
