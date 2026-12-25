//! What someone wants to change about an album in the library. Nothing in here reads
//! files or uses the network.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use recension_core::file::FileKind;
use recension_core::import::Note;
use recension_core::lyrics::has_timestamps;
use recension_core::problem::ProblemKind;
use recension_core::tags::{Entry, Key, Tags};
use recension_core::text::{count, printable};
use recension_core::track::Codec;
use recension_index::Stamp;
use recension_match::pick::{IdDoubt, Verdict};

use crate::import::{self, Cover, CoverOrigin, Lyrics};

/// An album in the library, and what should change about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Album {
    /// What its files say, and what we found out about it, the same way as during an
    /// import. Its songs have the tags from now on, including those that are only in ID3
    /// tags of FLAC files.
    pub found: import::Album,
    /// What to look for.
    pub fixes: BTreeSet<ProblemKind>,
    /// Whether the songs get the tags of the release.
    pub wants_release: bool,
    /// New lyrics, by the position of the song. If they're empty, the song loses its own.
    pub lyrics: BTreeMap<usize, String>,
    /// A new cover.
    pub cover: Option<Cover>,
    /// The values that someone wants, by the position of the song and the name of the tag
    /// in uppercase. Without any, the tag goes.
    pub(super) typed: BTreeMap<(usize, String), Vec<String>>,
    /// What we know about each song besides.
    pub(super) songs: Vec<Song>,
    /// The covers right in its folder.
    pub(super) covers: Vec<(PathBuf, Stamp)>,
    /// Where its new cover goes, without the extension.
    pub(super) folder: PathBuf,
    /// Whether players find no cover file.
    pub(super) lacks_cover: bool,
}

/// A song in the library. Its paths are relative to that.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Song {
    pub path: PathBuf,
    /// Exactly what's in its tags, without those that are in the wrong place.
    pub tags: Tags,
    /// All files with its lyrics.
    pub lyrics: Vec<(PathBuf, Stamp)>,
    /// Whether it has no lyrics with timestamps.
    pub lacks_lyrics: bool,
    /// Why we can't write its tags.
    pub obstacle: Option<String>,
}

/// A tag of a song that would change, or that someone has decided about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The name in uppercase, such as `TITLE`.
    pub name: String,
    /// What the file says. Empty if the tag is new.
    pub now: Vec<String>,
    /// What it will say. Empty if the tag goes.
    pub after: Vec<String>,
    /// Whether someone has decided that. Then it can also be the same as before.
    pub is_typed: bool,
}

/// What would happen to an album.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Planned {
    /// Changes that all songs have in common.
    pub shared: Vec<Change>,
    /// The other changes of each song.
    pub songs: Vec<Vec<Change>>,
    /// The songs that get a new version, by position, and all their new tags.
    pub retagged: Vec<(usize, Tags)>,
    /// New files relative to the library, and their content.
    pub written: Vec<(PathBuf, Arc<Vec<u8>>)>,
    /// Files relative to the library that go to the trash.
    pub replaced: Vec<(PathBuf, Stamp)>,
    /// What's good to know, one line each.
    pub notes: Vec<String>,
}

impl Planned {
    /// Whether nothing would change.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.retagged.is_empty() && self.written.is_empty() && self.replaced.is_empty()
    }
}

/// Why a tag can't have this name.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidName {
    /// Files can't store it.
    #[error("a tag can't have the name \"{}\"", printable(.0))]
    Unusable(String),
    /// Lyrics are also in their own files.
    #[error("change the lyrics of a song instead of its tag {0}")]
    Lyrics(String),
}

impl Album {
    /// The song with this path in the library.
    #[must_use]
    pub fn song(&self, path: &Path) -> Option<usize> {
        self.songs.iter().position(|song| song.path == path)
    }

    /// Whether someone has to decide which release it is, or whether to use it. Until
    /// then, nothing from there is used.
    #[must_use]
    pub fn open_question(&self) -> Option<Verdict> {
        let verdict = self.found.matches.verdict;
        (self.wants_release && !self.is_release_clear()).then_some(verdict)
    }

    pub(super) const fn is_release_clear(&self) -> bool {
        self.found.is_confirmed
            || !matches!(
                self.found.matches.verdict,
                Verdict::Confirm | Verdict::NoMatch | Verdict::Kept(Some(IdDoubt::Tracks))
            )
    }

    /// Replaces a tag of some songs. Without values, it goes.
    ///
    /// # Errors
    ///
    /// If a tag can't have this name.
    pub fn set_tag(
        &mut self,
        songs: impl IntoIterator<Item = usize>,
        name: &str,
        values: &[String],
    ) -> Result<(), InvalidName> {
        let is_usable = |byte: u8| matches!(byte, b' '..=b'}') && byte != b'=';
        let name = name.trim().to_ascii_uppercase();
        if name.is_empty() || !name.bytes().all(is_usable) {
            return Err(InvalidName::Unusable(name));
        }
        if Key::Lyrics.names().contains(&&*name) {
            return Err(InvalidName::Lyrics(name));
        }
        let values = values.iter().filter(|value| !value.trim().is_empty());
        let values: Vec<_> = values.cloned().collect();
        for song in songs {
            self.typed.insert((song, name.clone()), values.clone());
        }
        Ok(())
    }

    /// Keeps a tag of some songs the way it is, whatever the release says.
    pub fn keep_tag(&mut self, songs: impl IntoIterator<Item = usize>, name: &str) {
        let name = name.to_ascii_uppercase();
        for song in songs {
            let values = values(&self.found.songs[song].tags, &name);
            self.typed.insert((song, name.clone()), values);
        }
    }

    /// Forgets what someone decided about a tag of some songs.
    pub fn reset_tag(&mut self, songs: impl IntoIterator<Item = usize>, name: &str) {
        for song in songs {
            self.typed.remove(&(song, name.to_ascii_uppercase()));
        }
    }

    /// The tags that the song at this position will have.
    #[must_use]
    pub fn tags(&self, song: usize) -> Tags {
        let is_release = self.wants_release && self.open_question().is_none();
        let mut tags = if is_release && self.found.release.is_some() {
            self.found.release_tags(song)
        } else {
            self.found.songs[song].tags.clone()
        };
        let any_name = (song, String::new())..(song + 1, String::new());
        for ((_, name), values) in self.typed.range(any_name) {
            tags.set(name.as_str(), values);
        }
        if let Some(text) = self.lyrics.get(&song) {
            for name in Key::Lyrics.names() {
                tags.set(*name, [""; 0]);
            }
            let text = Some(text).filter(|text| !text.is_empty());
            tags.set(Key::Lyrics.names()[0], text);
        }
        if self.fixes.contains(&ProblemKind::Tags) {
            let entries = tags.entries().iter().cloned();
            tags = entries
                .filter(|entry| matches!(entry, Entry::Field { .. }))
                .collect();
        }
        tags
    }

    /// Everything that would happen.
    #[must_use]
    pub fn plan(&self) -> Planned {
        let mut planned = Planned::default();
        let repairs = self.fixes.contains(&ProblemKind::Tags);
        let (mut damaged, mut stray, mut checksums) = (0, 0, 0);
        for (position, song) in self.songs.iter().enumerate() {
            let audio = &self.found.songs[position].audio;
            let tags = self.tags(position);
            // What's in the wrong place isn't a change, unless something else is.
            let loses_damage = tags.has_malformed() != song.tags.has_malformed();
            let differs = !differences(&self.found.songs[position].tags, &tags).is_empty();
            let is_changed = differs || loses_damage || repairs && audio.has_stray_id3;
            if is_changed && let Some(obstacle) = &song.obstacle {
                planned.notes.push(import::about(&song.path, obstacle));
                planned.songs.push(Vec::new());
                continue;
            }
            let mut changes = if is_changed {
                differences(&song.tags, &tags)
            } else {
                Vec::new()
            };
            for ((_, name), after) in self.typed.iter().filter(|((song, _), _)| *song == position) {
                match changes.iter_mut().find(|change| change.name == *name) {
                    Some(change) => change.is_typed = true,
                    None => changes.push(Change {
                        name: name.clone(),
                        now: values(&song.tags, name),
                        after: after.clone(),
                        is_typed: true,
                    }),
                }
            }
            changes.retain(|change| !Key::Lyrics.names().contains(&&*change.name));
            planned.songs.push(changes);
            if is_changed {
                damaged += usize::from(loses_damage);
                stray += usize::from(audio.has_stray_id3);
                checksums += usize::from(audio.codec == Codec::Flac && audio.md5.is_none());
                planned.retagged.push((position, tags));
            }
        }
        if let Some(first) = planned.songs.first() {
            let is_shared =
                |change: &&Change| planned.songs.iter().all(|song| song.contains(change));
            planned.shared = first.iter().filter(is_shared).cloned().collect();
        }
        for song in &mut planned.songs {
            song.retain(|change| !planned.shared.contains(change));
        }

        self.plan_lyrics(&mut planned);
        self.plan_cover(&mut planned);
        if damaged > 0 {
            let songs = count(damaged, "song");
            planned
                .notes
                .push(format!("removes damaged tags from {songs}"));
        }
        if stray > 0 {
            let songs = count(stray, "song");
            let note = format!("moves the ID3 tags of {songs} to where they belong in FLAC files");
            planned.notes.push(note);
        }
        if checksums > 0 {
            planned
                .notes
                .push(Note::NewChecksums(checksums).to_string());
        }
        planned.notes.extend(self.found.warnings.iter().cloned());
        planned.notes.extend(self.found.unanswered.iter().cloned());
        planned
    }

    /// Lyrics are in the tags, and beside the song.
    fn plan_lyrics(&self, planned: &mut Planned) {
        for (&song, text) in &self.lyrics {
            let song = &self.songs[song];
            let is_synced = has_timestamps(text);
            let new = song
                .path
                .with_extension(if is_synced { "lrc" } else { "txt" });
            // Another song could have the same name, with another extension.
            if planned.written.iter().any(|(path, _)| *path == new) {
                continue;
            }
            // Those without timestamps are still good for reading.
            let is_old = |path: &Path| !is_synced || FileKind::of(path) == FileKind::SyncedLyrics;
            for old in song.lyrics.iter().filter(|(path, _)| is_old(path)) {
                if !planned.replaced.contains(old) {
                    planned.replaced.push(old.clone());
                }
            }
            if !text.is_empty() {
                let content = Arc::new(text.clone().into_bytes());
                planned.written.push((new, content));
            }
        }
        let missing = self.songs.iter().enumerate();
        let missing = missing
            .filter(|(position, song)| song.lacks_lyrics && !self.lyrics.contains_key(position))
            .count();
        if self.fixes.contains(&ProblemKind::Lyrics) && missing > 0 {
            let songs = count(missing, "song");
            let note = format!("there are no lyrics with timestamps for {songs}");
            planned.notes.push(note);
        }
    }

    fn plan_cover(&self, planned: &mut Planned) {
        let Some(cover) = &self.cover else {
            if self.fixes.contains(&ProblemKind::Cover) && self.lacks_cover {
                planned.notes.push("there's no cover for it".to_owned());
            }
            return;
        };
        let path = self.folder.join(format!("cover.{}", cover.extension));
        planned.written.push((path, Arc::clone(&cover.content)));
        planned.replaced.extend(self.covers.iter().cloned());
        let is_own = matches!(cover.origin, CoverOrigin::Song(_));
        let mut songs = self.found.songs.iter();
        if !is_own && songs.any(|song| song.audio.has_picture) {
            let note = "the pictures inside of the songs stay the way they are";
            planned.notes.push(note.to_owned());
        }
    }

    /// Uses the lyrics and the cover that we found, unless someone chose others.
    pub(super) fn use_found(&mut self) {
        if self.fixes.contains(&ProblemKind::Lyrics) {
            let songs = self.songs.iter().enumerate();
            for (position, _) in songs.filter(|(_, song)| song.lacks_lyrics) {
                let text = match &self.found.songs[position].lyrics {
                    Lyrics::Online(text) => text,
                    Lyrics::Own(text) if has_timestamps(text) => text,
                    _ => continue,
                };
                self.lyrics.entry(position).or_insert_with(|| text.clone());
            }
        }
        let is_online = |cover: &Cover| {
            matches!(
                cover.origin,
                CoverOrigin::Release | CoverOrigin::OtherEdition
            )
        };
        if self.wants_cover() && self.cover.as_ref().is_none_or(is_online) {
            self.cover.clone_from(&self.found.cover);
        }
    }

    pub(super) fn wants_cover(&self) -> bool {
        self.fixes.contains(&ProblemKind::Cover) && self.lacks_cover
    }
}

fn values(tags: &Tags, name: &str) -> Vec<String> {
    tags.named(name).map(str::to_owned).collect()
}

/// The tags with other values, in the order of the new ones. Those that go come last.
fn differences(now: &Tags, after: &Tags) -> Vec<Change> {
    let mut changes: Vec<Change> = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in after.entries().iter().chain(now.entries()) {
        let Entry::Field { name, .. } = entry else {
            continue;
        };
        let name = name.to_ascii_uppercase();
        if !seen.insert(name.clone()) {
            continue;
        }
        let change = Change {
            now: values(now, &name),
            after: values(after, &name),
            name,
            is_typed: false,
        };
        if change.now != change.after {
            changes.push(change);
        }
    }
    changes
}
