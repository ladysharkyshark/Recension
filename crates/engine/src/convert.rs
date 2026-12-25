//! Converts songs that are in the library already.
//!
//! [`Engine::plan_convert`](crate::Engine::plan_convert) scans the library and shows what
//! would change. Nothing does until someone calls [`Prepared::run`]. Then this uses the
//! same steps as an [import](crate::import::run): each new file is checked, and the old
//! ones go to the trash, one album after the other.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use recension_core::convert::{self as rules, Plan, Song};
use recension_core::import::{Content, NewFile};
use recension_core::library::Library;
use recension_core::tags::Tags;
use recension_core::text::{count, printable, size};
use recension_core::track::Conversion;
use recension_index::Stamp;

use crate::import::run::{self, Prepare};
use crate::import::{Space, free_space};
use crate::scan;
use crate::{Engine, Running};

/// Makes the new file of a song.
struct Converter;

impl Prepare for Converter {
    /// The tags come from the song itself, because it may have some that the index
    /// doesn't know.
    fn song(
        &self,
        song: Vec<u8>,
        conversion: Option<Conversion>,
        _: &Tags,
    ) -> Result<Vec<u8>, String> {
        let conversion = conversion.ok_or("there's nothing to convert")?;
        let new = recension_codec::to_flac(song.clone(), conversion);
        let new = new.map_err(|error| error.to_string())?;
        recension_tags::move_tags(&song, &new).map_err(|error| error.to_string())
    }
}

/// A plan that's ready to run.
///
/// Until this is dropped, no one else can change the library.
#[derive(Debug)]
pub struct Prepared {
    /// Originals from an interrupted import that should be in the trash, and why they
    /// aren't.
    pub kept_originals: Vec<(PathBuf, String)>,
    engine: Engine,
    library: Library,
    plan: Plan,
    totals: Totals,
    stamps: HashMap<PathBuf, Stamp>,
    /// Open and locked.
    lock: Arc<File>,
}

/// How much would change, without the albums that don't fit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    /// How many albums have songs to convert.
    pub albums: usize,
    /// How many songs.
    pub songs: usize,
    /// How large they are now, in bytes. This much goes to the trash.
    pub before: u64,
    /// About how large they will be.
    pub after: u64,
    /// How many albums have to wait, because the disk has too little space.
    pub waiting: usize,
}

/// Like `2 albums to convert: 20 songs, from 2.1 GB to about 700 MB`.
impl fmt::Display for Totals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} to convert: {}, from {} to about {}",
            count(self.albums, "album"),
            count(self.songs, "song"),
            size(self.before),
            size(self.after),
        )
    }
}

impl Prepared {
    /// The albums that would change.
    #[must_use]
    pub fn albums(&self) -> &[rules::Album] {
        &self.plan.albums
    }

    /// What to call an album, like `Homogenic by Björk`.
    #[must_use]
    pub fn title(&self, album: &rules::Album) -> String {
        let album = &self.library.albums()[album.album];
        let title = album.title.as_deref().unwrap_or("Untitled");
        let artist = album.artist.as_deref().unwrap_or("unknown");
        printable(&format!("{title} by {artist}"))
    }

    /// What happens to an album, like `10 songs: FLAC, 24-bit, 96 kHz, stereo → 16-bit,
    /// 48 kHz`. There's one line for each format, and one for each song that gets another
    /// name.
    #[must_use]
    pub fn describe(&self, album: &rules::Album) -> Vec<String> {
        let mut formats: Vec<(String, usize)> = Vec::new();
        let mut names = Vec::new();
        for song in &album.songs {
            let old = &self.library.tracks()[song.track].track;
            let format = format!("{} → {}", old.audio, song.conversion);
            match formats.iter_mut().find(|(known, _)| *known == format) {
                Some((_, songs)) => *songs += 1,
                None => formats.push((format, 1)),
            }
            if old.path != song.to {
                let name = |path: &Path| {
                    let name = path.file_name().unwrap_or_default();
                    printable(&name.to_string_lossy())
                };
                names.push(format!("{} → {}", name(&old.path), name(&song.to)));
            }
        }
        let formats = formats.into_iter();
        let formats = formats.map(|(format, songs)| format!("{}: {format}", count(songs, "song")));
        formats.chain(names).collect()
    }

    /// Songs that can't be converted.
    #[must_use]
    pub fn left_out(&self) -> &[(PathBuf, rules::Reason)] {
        &self.plan.left_out
    }

    /// How much would change.
    #[must_use]
    pub const fn totals(&self) -> Totals {
        self.totals
    }

    /// Converts everything in the plan. The positions in the events and results
    /// are those in [`albums`](Self::albums). Can be stopped at any time, and the next
    /// plan has the rest.
    #[must_use = "dropping this cancels the run"]
    pub fn run(&self) -> Running<run::Event, run::Summary> {
        let albums: Vec<_> = self
            .albums()
            .iter()
            .map(|album| self.album(album))
            .collect();
        let engine = self.engine.clone();
        let lock = Arc::clone(&self.lock);
        Running::start(move |report, cancel| {
            let summary = engine.change_library(&albums, &Converter, report, cancel);
            drop(lock);
            summary
        })
    }

    /// What to do with an album.
    fn album(&self, album: &rules::Album) -> run::Album {
        let library = &self.engine.config.library;
        let mut result = run::Album {
            title: self.title(album),
            ..run::Album::default()
        };
        for (position, song) in album.songs.iter().enumerate() {
            let old = &self.library.tracks()[song.track].track.path;
            let stamp = stamp(&self.stamps, old);
            result.songs.push(run::Song {
                source: library.join(old),
                stamp,
                tags: Tags::default(),
            });
            result.files.push(NewFile {
                path: song.to.clone(),
                content: Content::Song(position, Some(song.conversion)),
            });
            result.replaced.push((old.clone(), stamp));
        }
        result
    }
}

/// An unknown one never fits, so nothing would be replaced.
fn stamp(stamps: &HashMap<PathBuf, Stamp>, path: &PathBuf) -> Stamp {
    stamps.get(path).copied().unwrap_or(Stamp::UNKNOWN)
}

/// See [`Engine::plan_convert`](crate::Engine::plan_convert). Returns `None` if cancelled.
pub(crate) fn prepare(
    engine: Engine,
    wanted: Option<&HashSet<PathBuf>>,
    report: impl FnMut(scan::Event),
    cancel: &AtomicBool,
) -> Result<Option<Prepared>, crate::Error> {
    let lock = engine.lock_import()?;
    let mut index = engine.open_index()?;
    let kept_originals = engine.scan_and_finish(&mut index, report, cancel)?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let library = engine.library()?;
    let stamps = index.stamps()?;
    let mut plan = rules::plan(&library, stamps.keys(), wanted);
    let spaces = [&engine.config.library, &engine.config.import].map(|folder| free_space(folder));
    let totals = fit(&mut plan, spaces, |song: &Song| {
        let track = &library.tracks()[song.track].track;
        let before = stamp(&stamps, &track.path).size;
        (before, song.conversion.estimate(&track.audio, before))
    });
    Ok(Some(Prepared {
        kept_originals,
        engine,
        library,
        plan,
        totals,
        stamps,
        lock,
    }))
}

/// Removes albums that don't fit on the disk. The old files stay there until someone
/// empties the trash, so they free no space. `free` is the space in the library, and the
/// one for prepared files, which only needs to hold one album at a time.
fn fit(plan: &mut Plan, free: [Option<u64>; 2], sizes: impl Fn(&Song) -> (u64, u64)) -> Totals {
    let mut totals = Totals::default();
    plan.albums.retain(|album| {
        let sizes = album.songs.iter().map(&sizes);
        let (before, after) = sizes.fold((0, 0), |sum, size| (sum.0 + size.0, sum.1 + size.1));
        let needed = [totals.after + after, after];
        let is_short = needed
            .into_iter()
            .zip(free)
            .any(|(needed, free)| Space { needed, free }.is_short());
        if is_short {
            totals.waiting += 1;
            return false;
        }
        totals.albums += 1;
        totals.songs += album.songs.len();
        totals.before += before;
        totals.after += after;
        true
    });
    totals
}

#[cfg(test)]
mod tests;
