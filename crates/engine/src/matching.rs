//! Finds out which release on MusicBrainz an album is.
//!
//! What it finds is remembered in the index, because nothing writes tags yet. An
//! ID in the files counts more than a guess, and what someone chose counts more
//! than anything else.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use recension_core::library::{Album, Library};
use recension_core::text::fold;
use recension_index::{AlbumKey, Index};
use recension_match::pick::{Doubt, Verdict};
use recension_match::{Files, Matches, Preferences, Release, pick, plain_title};
use recension_musicbrainz::api::ids::Mbid;
use recension_musicbrainz::api::model;
use recension_musicbrainz::api::transport::BlockingTransport;
use recension_musicbrainz::{Cache, Client, Error as WebError, Found, Query, connect};
use serde::{Deserialize, Serialize};

pub use recension_match as releases;
pub use recension_musicbrainz::Link;

use crate::files::Disk;
use crate::scan::{self, Options};
use crate::{Engine, Running, real_path};

/// How many albums to look at for each search. The right one is nearly always the
/// first.
const GROUPS: usize = 3;

/// Why there's no result.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// MusicBrainz didn't answer.
    #[error(transparent)]
    MusicBrainz(#[from] WebError),
    /// Nothing is behind the link.
    #[error("there's no such release on MusicBrainz")]
    NoSuchRelease,
    /// There's nothing to match.
    #[error("there's no music in {}", .0.display())]
    NoMusic(PathBuf),
    /// The folder for the answers couldn't be created.
    #[error("couldn't create {}: {error}", path.display())]
    Folder {
        /// The folder.
        path: PathBuf,
        /// What the system said.
        error: std::io::Error,
    },
}

impl From<WebError> for crate::Error {
    fn from(error: WebError) -> Self {
        Error::from(error).into()
    }
}

/// What's happening.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Reading a folder outside of the library.
    Reading(scan::Event),
    /// About to look for an album.
    Searching {
        /// How many came before this one.
        done: usize,
        /// How many there are.
        total: usize,
        /// Its title, if it has one.
        title: Option<String>,
    },
}

/// Which release an album is, as far as we know.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    /// The release, unless nothing was found.
    pub release: Option<Release>,
    /// How sure we were.
    pub verdict: Verdict,
    /// Whether someone chose it.
    #[serde(skip)]
    pub is_chosen: bool,
    /// How many songs the album had. With more or fewer, a guess is worthless.
    songs: usize,
}

/// An album and the releases it could be.
#[derive(Clone, Debug, PartialEq)]
pub struct Matched {
    /// Its position in the library, if it's in there.
    pub album: Option<usize>,
    /// Where it is. For an album in the library, it's relative to that.
    pub folder: PathBuf,
    /// What its files say.
    pub files: Files,
    /// The releases, with the pick first.
    pub matches: Matches,
    /// Whether someone chose the pick.
    pub is_chosen: bool,
}

/// What a search for many albums did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// How many albums it looked for.
    pub searched: usize,
    /// Titles of albums where MusicBrainz's answer made no sense, and why.
    pub failures: Vec<(String, String)>,
    /// Whether it was stopped early.
    pub cancelled: bool,
}

impl Engine {
    /// What's known about the albums in `library`, by their position. Albums that
    /// nobody has looked for are missing.
    ///
    /// # Errors
    ///
    /// If the index can't be read.
    pub fn picks(&self, library: &Library) -> Result<HashMap<usize, Pick>, crate::Error> {
        Ok(picks(&self.open_index()?, library)?)
    }

    /// Looks for the releases of all albums that have none yet, and remembers them.
    /// If `again`, it also replaces earlier picks, but never what someone chose.
    #[must_use = "dropping this cancels it"]
    pub fn match_missing(&self, again: bool) -> Running<Event, Summary> {
        let engine = self.clone();
        Running::start(move |report, cancel| {
            let client = engine.client(cancel, again)?;
            let library = engine.library()?;
            let index = engine.open_index()?;
            match_missing(
                &client,
                &index,
                &library,
                &engine.preferences(),
                again,
                report,
            )
        })
    }

    /// Compares an album with all releases it could be. This asks MusicBrainz
    /// again if `again`, instead of using saved answers.
    ///
    /// The result becomes its pick, unless its files already have an ID or someone
    /// chose another one.
    ///
    /// # Panics
    ///
    /// If `album` isn't a position in [`Library::albums`].
    #[must_use = "dropping this cancels it"]
    pub fn match_album(
        &self,
        library: &Library,
        album: usize,
        again: bool,
    ) -> Running<Event, Matched> {
        let engine = self.clone();
        let album = Known::new(library, album);
        Running::start(move |_, cancel| {
            let client = engine.client(cancel, again)?;
            match_album(&client, &engine.open_index()?, album, &engine.preferences())
        })
    }

    /// Compares all albums in a folder with the releases they could be. The folder
    /// can be anywhere. This remembers nothing, except for albums in the library.
    #[must_use = "dropping this cancels it"]
    pub fn match_folder(&self, folder: PathBuf, again: bool) -> Running<Event, Vec<Matched>> {
        let engine = self.clone();
        Running::start(move |report, cancel| {
            let client = engine.client(cancel, again)?;
            let index = engine.open_index()?;
            let preferences = engine.preferences();
            let inside = real_path(&folder)
                .strip_prefix(real_path(&engine.config.library))
                .map(PathBuf::from);
            let (library, positions) = if let Ok(inside) = &inside {
                let library = engine.library()?;
                let albums = library.albums().iter().enumerate();
                let positions = albums
                    .filter(|(_, album)| album.folder.starts_with(inside))
                    .map(|(position, _)| position);
                let positions: Vec<_> = positions.collect();
                (library, positions)
            } else {
                let library = read_folder(&folder, report, cancel)?;
                let positions = (0..library.albums().len()).collect();
                (library, positions)
            };
            if positions.is_empty() {
                return Err(Error::NoMusic(folder).into());
            }

            let mut results = Vec::new();
            let total = positions.len();
            for (done, position) in positions.into_iter().enumerate() {
                let title = library.albums()[position].title.clone();
                report(Event::Searching { done, total, title });
                let album = Known::new(&library, position);
                results.push(if inside.is_ok() {
                    match_album(&client, &index, album, &preferences)?
                } else {
                    let matches = find(&client, &album.files, &preferences)?;
                    Matched {
                        album: None,
                        folder: folder.join(album.key.folder),
                        files: album.files,
                        matches,
                        is_chosen: false,
                    }
                });
            }
            Ok(results)
        })
    }

    /// Remembers that an album is the release behind `link`. For a release group,
    /// that's the edition that fits best.
    ///
    /// # Panics
    ///
    /// If `album` isn't a position in [`Library::albums`].
    #[must_use = "dropping this cancels it"]
    pub fn choose_release(
        &self,
        library: &Library,
        album: usize,
        link: Link,
    ) -> Running<Event, Matched> {
        let engine = self.clone();
        let album = Known::new(library, album);
        Running::start(move |_, cancel| {
            let client = engine.client(cancel, false)?;
            choose_release(
                &client,
                &engine.open_index()?,
                album,
                &link,
                &engine.preferences(),
            )
        })
    }

    /// Remembers that an album is this release, which some search has found. Unlike
    /// [`choose_release`](Self::choose_release), this doesn't ask MusicBrainz.
    ///
    /// # Errors
    ///
    /// If the index can't be written.
    ///
    /// # Panics
    ///
    /// If `album` isn't a position in [`Library::albums`].
    pub fn keep_release(
        &self,
        library: &Library,
        album: usize,
        release: Release,
    ) -> Result<(), crate::Error> {
        keep_release(
            &self.open_index()?,
            Known::new(library, album),
            release,
            &self.preferences(),
        )
    }

    /// Looks for an album by hand, and remembers nothing.
    ///
    /// `text` can be a [`Link`], or words to search for. The best release comes
    /// first, or the one behind the link.
    ///
    /// # Panics
    ///
    /// If `album` isn't a position in [`Library::albums`].
    #[must_use = "dropping this cancels it"]
    pub fn look_up(
        &self,
        library: &Library,
        album: usize,
        text: String,
    ) -> Running<Event, Matched> {
        let engine = self.clone();
        let album = Known::new(library, album);
        Running::start(move |_, cancel| {
            let client = engine.client(cancel, false)?;
            Ok(look_up(&client, album, &text, &engine.preferences())?)
        })
    }

    /// Forgets what someone chose for an album, or what we picked.
    ///
    /// # Errors
    ///
    /// If the index can't be written.
    ///
    /// # Panics
    ///
    /// If `album` isn't a position in [`Library::albums`].
    pub fn forget_release(&self, library: &Library, album: usize) -> Result<(), crate::Error> {
        let key = key(&library.albums()[album]);
        Ok(self.open_index()?.forget_pick(&key)?)
    }

    pub(crate) fn preferences(&self) -> Preferences {
        Preferences {
            countries: self.config.countries.clone(),
        }
    }

    pub(crate) fn client<'a>(
        &self,
        cancel: &'a AtomicBool,
        refresh: bool,
    ) -> Result<Client<'a>, Error> {
        let folder = &self.config.musicbrainz;
        fs::create_dir_all(folder).map_err(|error| Error::Folder {
            path: folder.clone(),
            error,
        })?;
        Ok(Client {
            api: connect().map_err(|error| WebError::Failed(error.into()))?,
            cache: Cache::open(&folder.join("answers.db")).map_err(WebError::from)?,
            refresh,
            cancel,
        })
    }
}

/// An album in the library.
struct Known {
    position: usize,
    key: AlbumKey,
    files: Files,
}

impl Known {
    fn new(library: &Library, position: usize) -> Self {
        let album = &library.albums()[position];
        let tracks = &library.tracks()[album.tracks.clone()];
        Self {
            position,
            key: key(album),
            files: Files::new(tracks.iter().map(|track| &track.track)),
        }
    }
}

fn key(album: &Album) -> AlbumKey {
    AlbumKey {
        folder: album.folder.clone(),
        title: fold(album.title.as_deref().unwrap_or_default()),
        artist: fold(album.artist.as_deref().unwrap_or_default()),
        own_id: album.musicbrainz_id.clone().unwrap_or_default(),
    }
}

/// See [`Engine::picks`].
pub(crate) fn picks(
    index: &Index,
    library: &Library,
) -> Result<HashMap<usize, Pick>, recension_index::Error> {
    let mut saved = index.picks()?;
    let mut picks = HashMap::new();
    for (position, album) in library.albums().iter().enumerate() {
        let Some(saved) = saved.remove(&key(album)) else {
            continue;
        };
        let pick: Pick = serde_json::from_str(&saved.details)
            .map_err(|_| recension_index::Error::Damaged("a release isn't readable"))?;
        if saved.is_chosen || pick.songs == album.tracks.len() {
            let is_chosen = saved.is_chosen;
            picks.insert(position, Pick { is_chosen, ..pick });
        }
    }
    Ok(picks)
}

fn save(index: &Index, matched: &Matched, key: &AlbumKey) -> Result<(), recension_index::Error> {
    let verdict = matched.matches.verdict;
    let best = matched.matches.candidates.first();
    let pick = Pick {
        release: best
            .filter(|_| matched.is_chosen || verdict != Verdict::NoMatch)
            .map(|best| best.release.clone()),
        verdict,
        is_chosen: matched.is_chosen,
        songs: matched.files.songs.len(),
    };
    index.save_pick(
        key,
        &recension_index::Pick {
            is_chosen: pick.is_chosen,
            details: serde_json::to_string(&pick).expect("it's only text and numbers"),
        },
    )
}

/// See [`Engine::match_missing`]. If MusicBrainz stops answering, whatever was found
/// before stays.
fn match_missing<T: BlockingTransport + 'static>(
    client: &Client<'_, T>,
    index: &Index,
    library: &Library,
    preferences: &Preferences,
    again: bool,
    report: impl Fn(Event),
) -> Result<Summary, crate::Error> {
    let known = picks(index, library)?;
    let is_missing = |&position: &usize| {
        let has_id = library.albums()[position].musicbrainz_id.is_some();
        !has_id
            && known
                .get(&position)
                .is_none_or(|pick| !pick.is_chosen && (again || pick.release.is_none()))
    };
    let missing: Vec<_> = (0..library.albums().len()).filter(is_missing).collect();
    let mut summary = Summary::default();
    for (done, &position) in missing.iter().enumerate() {
        let title = library.albums()[position].title.clone();
        report(Event::Searching {
            done,
            total: missing.len(),
            title: title.clone(),
        });
        let album = Known::new(library, position);
        match find(client, &album.files, preferences) {
            Ok(matches) => {
                let matched = Matched {
                    album: Some(position),
                    folder: album.key.folder.clone(),
                    files: album.files,
                    matches,
                    is_chosen: false,
                };
                save(index, &matched, &album.key)?;
                summary.searched += 1;
            }
            // The others may still work.
            Err(error @ WebError::Unexpected(_)) => {
                let title = title.unwrap_or_else(|| album.key.folder.display().to_string());
                summary.failures.push((title, error.to_string()));
            }
            Err(WebError::Cancelled) => {
                summary.cancelled = true;
                break;
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(summary)
}

/// See [`Engine::match_album`].
fn match_album<T: BlockingTransport + 'static>(
    client: &Client<'_, T>,
    index: &Index,
    album: Known,
    preferences: &Preferences,
) -> Result<Matched, crate::Error> {
    let saved = index.picks()?.remove(&album.key);
    let chosen = saved.filter(|pick| pick.is_chosen);
    let mut matched = Matched {
        album: Some(album.position),
        folder: album.key.folder.clone(),
        is_chosen: chosen.is_some(),
        files: album.files,
        matches: Matches {
            candidates: Vec::new(),
            verdict: Verdict::NoMatch,
        },
    };
    if let Some(chosen) = chosen {
        let chosen: Pick = serde_json::from_str(&chosen.details)
            .map_err(|_| recension_index::Error::Damaged("a release isn't readable"))?;
        let id = chosen.release.and_then(|release| release.id.parse().ok());
        let matches = match id {
            Some(id) => with_release(client, &matched.files, id, preferences)?,
            None => None,
        };
        matched.matches = matches.ok_or(Error::NoSuchRelease)?;
        return Ok(matched);
    }
    matched.matches = find(client, &matched.files, preferences)?;
    if album.key.own_id.is_empty() {
        save(index, &matched, &album.key)?;
    }
    Ok(matched)
}

/// See [`Engine::choose_release`].
fn choose_release<T: BlockingTransport + 'static>(
    client: &Client<'_, T>,
    index: &Index,
    album: Known,
    link: &Link,
    preferences: &Preferences,
) -> Result<Matched, crate::Error> {
    let matches = match link {
        Link::Release(id) => with_release(client, &album.files, *id, preferences)?,
        Link::Group(id) => {
            let editions = client.editions(*id)?;
            let files = Files {
                // Otherwise that one would win.
                release: None,
                ..album.files.clone()
            };
            let mut matches = pick(&files, editions, preferences);
            if let Some(best) = matches.candidates.first() {
                // The same as if someone had chosen that edition.
                let files = Files {
                    release: Some(best.release.id.clone()),
                    ..files
                };
                matches = pick(&files, releases_of(matches), preferences);
            }
            Some(matches).filter(|matches| !matches.candidates.is_empty())
        }
    };
    let matched = Matched {
        album: Some(album.position),
        folder: album.key.folder.clone(),
        files: album.files,
        matches: matches.ok_or(Error::NoSuchRelease)?,
        is_chosen: true,
    };
    save(index, &matched, &album.key)?;
    Ok(matched)
}

fn keep_release(
    index: &Index,
    album: Known,
    release: Release,
    preferences: &Preferences,
) -> Result<(), crate::Error> {
    let files = Files {
        release: Some(release.id.clone()),
        ..album.files
    };
    let matched = Matched {
        album: Some(album.position),
        folder: album.key.folder.clone(),
        matches: pick(&files, vec![release], preferences),
        files,
        is_chosen: true,
    };
    Ok(save(index, &matched, &album.key)?)
}

fn look_up<T: BlockingTransport + 'static>(
    client: &Client<'_, T>,
    album: Known,
    text: &str,
    preferences: &Preferences,
) -> Result<Matched, Error> {
    Ok(Matched {
        album: Some(album.position),
        matches: find_text(client, &album.files, text, preferences)?,
        folder: album.key.folder,
        files: album.files,
        is_chosen: false,
    })
}

/// Compares the files with the release behind a link, or with whatever a search for
/// this text finds.
pub(crate) fn find_text<T: BlockingTransport + 'static>(
    client: &Client<'_, T>,
    files: &Files,
    text: &str,
    preferences: &Preferences,
) -> Result<Matches, Error> {
    let files = Files {
        release: None,
        ..files.clone()
    };
    let link = Link::parse(text);
    if let Some(Link::Release(id)) = link {
        let matches = with_release(client, &files, id, preferences)?;
        return matches.ok_or(Error::NoSuchRelease);
    }
    let groups = if let Some(Link::Group(id)) = link {
        vec![id]
    } else {
        let found = client.search(&Query::Text(text.to_owned()))?;
        groups(found, files.songs.len())
    };
    let mut releases = Vec::new();
    for group in groups.into_iter().take(GROUPS) {
        releases.extend(client.editions(group)?);
    }
    Ok(pick(&files, releases, preferences))
}

/// Compares the files with this release and the other editions of its album.
/// Returns `None` if there's no such release.
fn with_release<T: BlockingTransport + 'static>(
    client: &Client<'_, T>,
    files: &Files,
    id: Mbid<model::Release>,
    preferences: &Preferences,
) -> Result<Option<Matches>, WebError> {
    let Some(release) = client.release(id)? else {
        return Ok(None);
    };
    let files = Files {
        // It's a different one if the release became part of another.
        release: Some(release.id.clone()),
        ..files.clone()
    };
    let mut editions = match release.group.parse() {
        Ok(group) => client.editions(group)?,
        Err(_) => Vec::new(),
    };
    editions.push(release);
    Ok(Some(pick(&files, editions, preferences)))
}

/// Finds the releases that an album could be.
///
/// If the files have an ID, it only looks at that album. Otherwise it searches in
/// different ways, until something fits.
pub(crate) fn find<T: BlockingTransport + 'static>(
    client: &Client<'_, T>,
    files: &Files,
    preferences: &Preferences,
) -> Result<Matches, WebError> {
    // The tags could contain anything.
    let release = files.release.as_deref().and_then(|id| id.parse().ok());
    if let Some(id) = release
        && let Some(matches) = with_release(client, files, id, preferences)?
    {
        return Ok(matches);
    }

    let mut matches = Matches {
        candidates: Vec::new(),
        verdict: Verdict::NoMatch,
    };
    let mut seen = HashSet::new();
    let known_group = files.group.as_deref().and_then(|id| id.parse().ok());
    let known_group = known_group.map(Search::Group);
    for search in known_group.into_iter().chain(searches(files)) {
        let groups = match search {
            Search::Group(id) => vec![id],
            Search::Query(query) => groups(client.search(&query)?, files.songs.len()),
            Search::Lengths => groups(
                client.search_lengths(&longest_disc(files))?,
                files.songs.len(),
            ),
        };
        let new = groups.into_iter().filter(|id| !seen.contains(id));
        for group in new.take(GROUPS).collect::<Vec<_>>() {
            let mut releases = releases_of(matches);
            releases.extend(client.editions(group)?);
            matches = pick(files, releases, preferences);
            seen.insert(group);
            if matches!(
                matches.verdict,
                Verdict::Picked | Verdict::Check(Doubt::Close(_))
            ) {
                return Ok(matches);
            }
        }
    }
    Ok(matches)
}

fn releases_of(matches: Matches) -> Vec<Release> {
    let candidates = matches.candidates.into_iter();
    candidates.map(|candidate| candidate.release).collect()
}

/// A way to look for an album.
enum Search {
    Group(Mbid<model::ReleaseGroup>),
    Query(Query),
    Lengths,
}

/// All ways to look for an album, the most exact first.
fn searches(files: &Files) -> Vec<Search> {
    let mut searches = Vec::new();
    if let Some(barcode) = &files.barcode {
        searches.push(Query::Barcode(barcode.clone()));
    }
    let title = files.title.as_deref().filter(|title| !title.is_empty());
    let album = |title: &str, artist: &Option<String>, loose| Query::Album {
        title: title.to_owned(),
        artist: artist.clone(),
        // Many albums have the same title.
        tracks: artist
            .is_none()
            .then(|| u32::try_from(files.songs.len()).unwrap_or(u32::MAX)),
        loose,
    };
    if let Some(title) = title {
        let plain = plain_title(title);
        searches.push(album(title, &files.artist, false));
        searches.push(album(plain, &files.artist, true));
        if files.artist.is_some() {
            // Soundtracks often have the composer in one place and the singers
            // in the other.
            searches.push(album(plain, &None, false));
        }
    }
    let mut searches: Vec<_> = searches.into_iter().map(Search::Query).collect();
    searches.push(Search::Lengths);
    searches
}

/// The lengths of the songs on the disc that has the most. Others may be too short
/// to recognise them.
fn longest_disc(files: &Files) -> Vec<Duration> {
    let mut discs: HashMap<_, Vec<_>> = HashMap::new();
    for song in &files.songs {
        discs.entry(song.disc).or_default().push(song.length);
    }
    let discs = discs.into_iter();
    let longest = discs.max_by_key(|(disc, songs)| (songs.len(), Reverse(*disc)));
    longest.map(|(_, songs)| songs).unwrap_or_default()
}

/// The albums of these releases. Those with an edition that has as many tracks as
/// there are songs come first.
fn groups(found: Vec<Found>, songs: usize) -> Vec<Mbid<model::ReleaseGroup>> {
    let (same, other): (Vec<_>, Vec<_>) = found
        .into_iter()
        .partition(|release| release.tracks == songs);
    let mut groups = Vec::new();
    for release in same.into_iter().chain(other) {
        if let Ok(group) = release.group.parse()
            && !groups.contains(&group)
        {
            groups.push(group);
        }
    }
    groups
}

/// Reads the music in a folder that has nothing to do with the library.
fn read_folder(
    folder: &Path,
    report: &dyn Fn(Event),
    cancel: &AtomicBool,
) -> Result<Library, crate::Error> {
    let mut index = Index::in_memory()?;
    let summary = scan::scan(
        &Disk::new(folder.to_owned()),
        &mut index,
        Options::default(),
        |event| report(Event::Reading(event)),
        cancel,
    )?;
    if summary.cancelled {
        return Err(WebError::Cancelled.into());
    }
    let everything = index.load()?;
    Ok(Library::new(
        everything.tracks,
        everything.other_files,
        everything.unreadable,
    ))
}

#[cfg(test)]
pub(crate) mod tests;
