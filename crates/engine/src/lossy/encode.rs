//! Turns the content of files in the library into what goes into the copy.

use std::io::Cursor;
use std::sync::Arc;

use recension_codec::picture;
use recension_core::lossy::Settings;
use recension_core::tags::Tags;

/// The slow part of making the copy. Tests use a fake one.
pub trait Encode: Sync {
    /// Encodes a song to Opus.
    ///
    /// # Errors
    ///
    /// If the song is damaged.
    fn song(&self, song: Song<'_>) -> Result<Encoded, String>;

    /// Encodes a cover to AVIF.
    ///
    /// # Errors
    ///
    /// If the cover is damaged.
    fn cover(&self, content: &[u8]) -> Result<Vec<u8>, String>;
}

/// A song to encode.
#[derive(Clone, Debug)]
pub struct Song<'a> {
    /// The whole file.
    pub content: Vec<u8>,
    /// Its tags.
    pub tags: &'a Tags,
    /// Which picture it should have.
    pub picture: SongPicture,
    /// How to encode it.
    pub settings: Settings,
}

/// Which picture a song should have.
#[derive(Clone, Debug)]
pub enum SongPicture {
    /// None.
    None,
    /// A small version of its own.
    Small,
    /// Its own, unchanged.
    Full,
    /// A small version of this image file.
    SmallOf(Arc<Vec<u8>>),
}

/// An encoded song.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Encoded {
    /// The whole file.
    pub content: Vec<u8>,
    /// Why it has no picture, although it should.
    pub picture_error: Option<String>,
}

/// Uses the real encoders.
#[derive(Clone, Copy, Debug)]
pub struct Encoders;

impl Encode for Encoders {
    fn song(&self, song: Song<'_>) -> Result<Encoded, String> {
        let (picture, picture_error) = match find_picture(&song) {
            Ok(picture) => (picture, None),
            // Music without a picture is better than none.
            Err(error) => (None, Some(error)),
        };
        let bitrate = song.settings.bitrate;
        let content = recension_codec::encode(song.content, song.tags, picture.as_deref(), bitrate)
            .map_err(|error| error.to_string())?;
        Ok(Encoded {
            content,
            picture_error,
        })
    }

    fn cover(&self, content: &[u8]) -> Result<Vec<u8>, String> {
        picture::to_avif(content).map_err(|error| error.to_string())
    }
}

fn find_picture(song: &Song<'_>) -> Result<Option<Vec<u8>>, String> {
    let own = || {
        recension_tags::read_cover(Cursor::new(song.content.as_slice()))
            .map_err(|error| error.to_string())
    };
    let small = |content: &[u8]| picture::small(content).map_err(|error| error.to_string());
    match &song.picture {
        SongPicture::None => Ok(None),
        SongPicture::Small => own()?.as_deref().map(small).transpose(),
        SongPicture::Full => own()?
            .map(|content| picture::embeddable(content).map_err(|error| error.to_string()))
            .transpose(),
        SongPicture::SmallOf(cover) => small(cover).map(Some),
    }
}
