//! Which songs in the library should become 16-bit FLAC files at 44.1 or 48 kHz.
//!
//! [`plan`] only looks at songs that aren't like that yet. They keep their names, except
//! for the extension. Lossy songs always stay the way they are.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::library::{Library, LibraryTrack};
use crate::names::comparable;
use crate::text::printable;
use crate::track::{Codec, Conversion};

/// What would be converted, and what wouldn't.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Albums with songs to convert.
    pub albums: Vec<Album>,
    /// Songs that stay the way they are, although they should be different.
    pub left_out: Vec<(PathBuf, Reason)>,
}

/// The songs of an album that would be converted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Album {
    /// Its position in [`Library::albums`].
    pub album: usize,
    /// Its songs. Others may be fine already.
    pub songs: Vec<Song>,
}

/// A song that would be converted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Song {
    /// Its position in [`Library::tracks`].
    pub track: usize,
    /// What it becomes.
    pub conversion: Conversion,
    /// Where the new file goes. Usually, that's where the old one is.
    pub to: PathBuf,
}

/// Why a song can't be converted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// We can't read the sound of this kind of file.
    Unsupported(Codec),
    /// This sample rate can't be divided evenly.
    UnusualRate(u32),
    /// It has fewer than 16 bits, and more wouldn't make it better.
    FewBits(u8),
    /// This other file has the name that the new one would get, or will have it.
    Taken(PathBuf),
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(codec) => write!(f, "{codec} files aren't supported"),
            Self::UnusualRate(rate) => {
                write!(f, "{} kHz is an unusual rate", f64::from(*rate) / 1000.0)
            }
            Self::FewBits(bits) => write!(f, "it only has {bits} bits"),
            Self::Taken(path) => {
                let path = printable(&path.to_string_lossy());
                write!(f, "{path} would have the same name")
            }
        }
    }
}

/// Decides what to convert. `files` are the paths of everything in the library, not only
/// music. If there are `wanted` songs, others don't matter.
#[must_use]
pub fn plan<'a>(
    library: &Library,
    files: impl IntoIterator<Item = &'a PathBuf>,
    wanted: Option<&HashSet<PathBuf>>,
) -> Plan {
    let files = files.into_iter().map(|file| (comparable(file), file));
    let mut taken: HashMap<_, _> = files.map(|(key, file)| (key, file.clone())).collect();
    let mut plan = Plan::default();
    for (position, album) in library.albums().iter().enumerate() {
        let mut songs = Vec::new();
        for track in album.tracks.clone() {
            let song = &library.tracks()[track];
            let path = &song.track.path;
            if song.track.audio.is_standard_format()
                || wanted.is_some_and(|wanted| !wanted.contains(path))
            {
                continue;
            }
            match convert(song, &taken) {
                Ok((conversion, to)) => {
                    taken.insert(comparable(&to), to.clone());
                    songs.push(Song {
                        track,
                        conversion,
                        to,
                    });
                }
                Err(reason) => plan.left_out.push((path.clone(), reason)),
            }
        }
        if !songs.is_empty() {
            plan.albums.push(Album {
                album: position,
                songs,
            });
        }
    }
    plan
}

fn convert(
    song: &LibraryTrack,
    taken: &HashMap<Vec<u8>, PathBuf>,
) -> Result<(Conversion, PathBuf), Reason> {
    let (path, audio) = (&song.track.path, &song.track.audio);
    if matches!(
        audio.codec,
        Codec::WavPack | Codec::MonkeysAudio | Codec::Dsd | Codec::Musepack
    ) {
        return Err(Reason::Unsupported(audio.codec));
    }
    let conversion = audio.conversion();
    // Dithering these now, and again once we can change their rate, would be worse than
    // waiting.
    let rate = conversion.map_or(audio.sample_rate, |to| to.sample_rate);
    if !matches!(rate, 44_100 | 48_000) {
        return Err(Reason::UnusualRate(rate));
    }
    let conversion =
        conversion.ok_or_else(|| Reason::FewBits(audio.bit_depth.unwrap_or_default()))?;
    let to = new_path(path);
    match taken.get(&comparable(&to)) {
        Some(other) if other != path => Err(Reason::Taken(other.clone())),
        _ => Ok((conversion, to)),
    }
}

fn new_path(path: &Path) -> PathBuf {
    let is_flac = |extension: &std::ffi::OsStr| extension.eq_ignore_ascii_case("flac");
    if path.extension().is_some_and(is_flac) {
        path.to_owned()
    } else {
        path.with_extension("flac")
    }
}
