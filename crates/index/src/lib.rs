//! Remembers what is in a music library, so that it doesn't have to be read
//! again every time.
//!
//! The index records what was on disk, what we put into the lossy copy, which
//! releases the albums are, and which albums are on their way into the library. Deleting it costs a new scan, a new copy, and the
//! releases that someone chose by hand.
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub use recension_core::file::Stamp;
use recension_core::library::Unreadable;
use recension_core::lossy::{Fingerprint, Made, Method, Origin};
use recension_core::tags::{Entry, Tags};
use recension_core::track::{Audio, Codec, Track};
use rusqlite::{
    Connection, OptionalExtension, Row, Transaction, TransactionBehavior, named_params, params,
};

/// Increase this whenever files would be read differently than before. The next
/// scan then reads all of them again.
const READER: i64 = 2;

/// Each entry takes the database one version further. Once released, never change
/// one. Add another instead.
const MIGRATIONS: [&str; 4] = [
    include_str!("schema.sql"),
    include_str!("made.sql"),
    include_str!("pick.sql"),
    include_str!("arriving.sql"),
];

/// Why the index can't be used.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// SQLite reported a problem.
    #[error("problem with the index: {0}")]
    Database(#[from] rusqlite::Error),
    /// Someone has already used a later version of Recension.
    #[error("the index was made by a newer version of Recension")]
    TooNew,
    /// There's something in it that we would never write.
    #[error("the index is damaged: {0}")]
    Damaged(&'static str),
}

/// What there is to remember about one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// Relative to the library's folder.
    pub path: PathBuf,
    /// From before the file was read.
    pub stamp: Stamp,
    /// What was in it.
    pub content: Content,
}

/// What was in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    /// Music.
    Audio(Audio, Tags),
    /// Music that couldn't be read, and why.
    Unreadable(String),
    /// Something else, which wasn't read.
    Other,
}

/// What identifies an album while its files can still change. Whatever it doesn't
/// have is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct AlbumKey {
    /// Relative to the library's folder.
    pub folder: PathBuf,
    /// The title.
    pub title: String,
    /// The album artist.
    pub artist: String,
    /// The release ID in its files.
    pub own_id: String,
}

/// Which release an album is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    /// Whether someone chose it.
    pub is_chosen: bool,
    /// Whatever the engine wants to remember about it.
    pub details: String,
}

/// A file that has to do with an album on its way into the library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arriving {
    /// What happens to it.
    pub role: Role,
    /// Where it is or will be. Relative to the library's folder, except for originals.
    pub path: PathBuf,
    /// Its state. For a new file, that's the prepared one.
    pub stamp: Stamp,
}

/// What happens to an [`Arriving`] file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// It gets into the library.
    New,
    /// It's in the library and has to make space.
    Old,
    /// It's in the library, and a new one with the same sound takes its place.
    Retagged,
    /// The new files were made from it, so it isn't needed anymore.
    Original,
}

impl Role {
    const ALL: [Self; 4] = [Self::New, Self::Old, Self::Retagged, Self::Original];

    const fn name(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Old => "old",
            Self::Retagged => "retagged",
            Self::Original => "original",
        }
    }
}

/// Everything in the index, ready for
/// [`Library::new`](recension_core::library::Library::new).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Everything {
    /// Audio files.
    pub tracks: Vec<Track>,
    /// Audio files that couldn't be read.
    pub unreadable: Vec<Unreadable>,
    /// The paths of all other files.
    pub other_files: Vec<PathBuf>,
}

/// An open index.
#[derive(Debug)]
pub struct Index {
    db: Connection,
}

impl Index {
    /// Opens the index at `path`, or creates it. Its folder has to exist.
    ///
    /// # Errors
    ///
    /// If the file can't be used, or comes from a newer version.
    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::prepare(Connection::open(path)?)
    }

    /// An index that disappears when it's closed.
    ///
    /// # Errors
    ///
    /// If SQLite fails.
    pub fn in_memory() -> Result<Self, Error> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(mut db: Connection) -> Result<Self, Error> {
        // The CLI and the GUI may both be running.
        db.busy_timeout(Duration::from_secs(10))?;
        db.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        migrate(&mut db)?;
        db.pragma_update(None, "foreign_keys", true)?;
        Ok(Self { db })
    }

    /// The path and stamp of every file.
    ///
    /// Files that an older version of the code has read get
    /// [`Stamp::UNKNOWN`].
    ///
    /// # Errors
    ///
    /// If SQLite fails.
    pub fn stamps(&self) -> Result<HashMap<PathBuf, Stamp>, Error> {
        let mut query = self
            .db
            .prepare("SELECT path, size, modified, changed, reader FROM file")?;
        let stamps = query.query_map([], |row| {
            let stamp = if row.get::<_, i64>("reader")? == READER {
                stamp(row)?
            } else {
                Stamp::UNKNOWN
            };
            Ok((path(row, "path")?, stamp))
        })?;
        Ok(stamps.collect::<Result<_, _>>()?)
    }

    /// Adds or replaces files, all or none.
    ///
    /// # Errors
    ///
    /// If SQLite fails. Then nothing has changed.
    pub fn save(&mut self, records: &[Record]) -> Result<(), Error> {
        let changes = self.db.transaction()?;
        for record in records {
            save(&changes, record)?;
        }
        Ok(changes.commit()?)
    }

    /// Forgets files, all or none. This doesn't touch the files themselves.
    ///
    /// # Errors
    ///
    /// If SQLite fails. Then nothing has changed.
    pub fn forget<'a>(&mut self, paths: impl IntoIterator<Item = &'a Path>) -> Result<(), Error> {
        let changes = self.db.transaction()?;
        for path in paths {
            forget(&changes, path)?;
        }
        Ok(changes.commit()?)
    }

    /// Loads everything.
    ///
    /// # Errors
    ///
    /// If SQLite fails, or the index is damaged.
    pub fn load(&mut self) -> Result<Everything, Error> {
        // Without a transaction, a scan could change things between the queries.
        let db = self.db.transaction()?;
        let mut query = db.prepare(
            "SELECT * FROM file LEFT JOIN audio ON audio.file = file.id ORDER BY file.id",
        )?;
        // In the same order, so that both can be read side by side.
        let mut tag_query = db.prepare("SELECT * FROM tag ORDER BY file, position")?;
        let mut tag_rows = tag_query.query([])?;
        let mut names = HashSet::new();
        let mut next_tag = tag_rows
            .next()?
            .map(|row| tag(row, &mut names))
            .transpose()?;

        let mut everything = Everything::default();
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get("id")?;
            let path = path(row, "path")?;
            if let Some(error) = row.get("error")? {
                everything.unreadable.push(Unreadable { path, error });
            } else if let Some(codec) = row.get::<_, Option<String>>("codec")? {
                let mut entries = Vec::new();
                while let Some((_, entry)) = next_tag.take_if(|(file, _)| *file == id) {
                    entries.push(entry?);
                    next_tag = tag_rows
                        .next()?
                        .map(|row| tag(row, &mut names))
                        .transpose()?;
                }
                everything.tracks.push(Track {
                    path,
                    audio: audio(row, &codec)?,
                    tags: entries.into_iter().collect(),
                });
            } else {
                everything.other_files.push(path);
            }
        }
        Ok(everything)
    }

    /// Whether there are no files in it.
    ///
    /// # Errors
    ///
    /// If SQLite fails.
    pub fn is_empty(&self) -> Result<bool, Error> {
        let first = self
            .db
            .query_row("SELECT 1 FROM file LIMIT 1", [], |_| Ok(()));
        Ok(first.optional()?.is_none())
    }

    /// What we put into the lossy copy, by its path in there.
    ///
    /// # Errors
    ///
    /// If SQLite fails, or the index is damaged.
    pub fn made(&self) -> Result<HashMap<PathBuf, Made>, Error> {
        self.load_made(false)
    }

    /// What we were about to put into the copy when we were interrupted. It may
    /// or may not be there.
    ///
    /// # Errors
    ///
    /// If SQLite fails, or the index is damaged.
    pub fn pending(&self) -> Result<HashMap<PathBuf, Made>, Error> {
        self.load_made(true)
    }

    fn load_made(&self, is_pending: bool) -> Result<HashMap<PathBuf, Made>, Error> {
        let mut query = self.db.prepare("SELECT * FROM made WHERE is_pending = ?")?;
        let mut rows = query.query([is_pending])?;
        let mut everything = HashMap::new();
        while let Some(row) = rows.next()? {
            let method: String = row.get("method")?;
            let method = METHODS
                .into_iter()
                .find(|&known| method_name(known) == method)
                .ok_or(Error::Damaged("unknown method"))?;
            let made = Made {
                origin: Origin {
                    source: path(row, "source")?,
                    method,
                    version: Fingerprint(row.get("version")?),
                    identity: Fingerprint(row.get("identity")?),
                },
                stamp: stamp(row)?,
            };
            everything.insert(path(row, "output")?, made);
        }
        Ok(everything)
    }

    /// Remembers that these files are about to be put into the copy. Afterwards,
    /// call [`settle`](Self::settle).
    ///
    /// # Errors
    ///
    /// If SQLite fails. Then nothing has changed.
    pub fn announce(&mut self, files: &[(PathBuf, Made)]) -> Result<(), Error> {
        let changes = self.db.transaction()?;
        for (output, made) in files {
            save_made(&changes, output, made, true)?;
        }
        Ok(changes.commit()?)
    }

    /// Remembers what is really in the copy now, and that some files are gone.
    /// Nothing is pending anymore.
    ///
    /// # Errors
    ///
    /// If SQLite fails. Then nothing has changed.
    pub fn settle(&mut self, done: &[(PathBuf, Made)], gone: &[PathBuf]) -> Result<(), Error> {
        let changes = self.db.transaction()?;
        changes.execute("DELETE FROM made WHERE is_pending", [])?;
        for output in gone {
            changes
                .prepare_cached("DELETE FROM made WHERE output = ?")?
                .execute([output.as_os_str().as_bytes()])?;
        }
        for (output, made) in done {
            save_made(&changes, output, made, false)?;
        }
        Ok(changes.commit()?)
    }

    /// The albums that are on their way into the library, by number. After an
    /// interruption, they may be in there already, or only a part of them.
    ///
    /// # Errors
    ///
    /// If SQLite fails, or the index is damaged.
    pub fn arriving(&self) -> Result<BTreeMap<u32, Vec<Arriving>>, Error> {
        let mut query = self
            .db
            .prepare("SELECT * FROM arriving ORDER BY album, position")?;
        let mut rows = query.query([])?;
        let mut albums: BTreeMap<u32, Vec<Arriving>> = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let role: String = row.get("role")?;
            let role = Role::ALL.into_iter().find(|known| known.name() == role);
            albums.entry(row.get("album")?).or_default().push(Arriving {
                role: role.ok_or(Error::Damaged("unknown role"))?,
                path: path(row, "path")?,
                stamp: stamp(row)?,
            });
        }
        Ok(albums)
    }

    /// Remembers that an album is about to get into the library. The order of the
    /// files stays. Afterwards, call [`settle_album`](Self::settle_album).
    ///
    /// # Errors
    ///
    /// If SQLite fails, or there's already an album with this number. Then nothing
    /// has changed.
    pub fn announce_album(&mut self, album: u32, files: &[Arriving]) -> Result<(), Error> {
        let changes = self.db.transaction()?;
        for (position, file) in files.iter().enumerate() {
            changes
                .prepare_cached(
                    "INSERT INTO arriving
                     VALUES (:album, :position, :role, :path, :size, :modified, :changed)",
                )?
                .execute(named_params! {
                    ":album": album,
                    ":position": position,
                    ":role": file.role.name(),
                    ":path": file.path.as_os_str().as_bytes(),
                    ":size": file.stamp.size,
                    ":modified": file.stamp.modified,
                    ":changed": file.stamp.changed,
                })?;
        }
        Ok(changes.commit()?)
    }

    /// Remembers that an album is in the library now, that `gone` aren't anymore, and
    /// that only its originals are left to take care of.
    ///
    /// # Errors
    ///
    /// If SQLite fails. Then nothing has changed.
    pub fn settle_album(
        &mut self,
        album: u32,
        records: &[Record],
        gone: &[&Path],
    ) -> Result<(), Error> {
        let changes = self.db.transaction()?;
        for path in gone {
            forget(&changes, path)?;
        }
        for record in records {
            save(&changes, record)?;
        }
        changes.execute(
            "DELETE FROM arriving WHERE album = ? AND role <> ?",
            params![album, Role::Original.name()],
        )?;
        Ok(changes.commit()?)
    }

    /// Forgets that an album was on its way into the library.
    ///
    /// # Errors
    ///
    /// If SQLite fails.
    pub fn forget_album(&self, album: u32) -> Result<(), Error> {
        self.db
            .execute("DELETE FROM arriving WHERE album = ?", [album])?;
        Ok(())
    }

    /// Which releases the albums are, as far as we know.
    ///
    /// # Errors
    ///
    /// If SQLite fails.
    pub fn picks(&self) -> Result<HashMap<AlbumKey, Pick>, Error> {
        let mut query = self.db.prepare("SELECT * FROM pick")?;
        let picks = query.query_map([], |row| {
            let album = AlbumKey {
                folder: path(row, "folder")?,
                title: row.get("title")?,
                artist: row.get("artist")?,
                own_id: row.get("own_id")?,
            };
            let pick = Pick {
                is_chosen: row.get("is_chosen")?,
                details: row.get("details")?,
            };
            Ok((album, pick))
        })?;
        Ok(picks.collect::<Result<_, _>>()?)
    }

    /// Remembers which release an album is. A pick of ours never replaces one that
    /// someone chose.
    ///
    /// # Errors
    ///
    /// If SQLite fails.
    pub fn save_pick(&self, album: &AlbumKey, pick: &Pick) -> Result<(), Error> {
        self.db.execute(
            "INSERT INTO pick VALUES (:folder, :title, :artist, :own_id, :is_chosen, :details)
             ON CONFLICT DO UPDATE
             SET is_chosen = excluded.is_chosen, details = excluded.details
             WHERE excluded.is_chosen OR NOT is_chosen",
            named_params! {
                ":folder": album.folder.as_os_str().as_bytes(),
                ":title": album.title,
                ":artist": album.artist,
                ":own_id": album.own_id,
                ":is_chosen": pick.is_chosen,
                ":details": pick.details,
            },
        )?;
        Ok(())
    }

    /// Forgets which release an album is, even if someone chose it.
    ///
    /// # Errors
    ///
    /// If SQLite fails.
    pub fn forget_pick(&self, album: &AlbumKey) -> Result<(), Error> {
        self.db.execute(
            "DELETE FROM pick WHERE folder = ? AND title = ? AND artist = ? AND own_id = ?",
            params![
                album.folder.as_os_str().as_bytes(),
                album.title,
                album.artist,
                album.own_id
            ],
        )?;
        Ok(())
    }
}

/// Brings the tables up to date.
fn migrate(db: &mut Connection) -> Result<(), Error> {
    let version = |db: &Connection| -> Result<usize, Error> {
        Ok(db.pragma_query_value(None, "user_version", |row| row.get(0))?)
    };
    let latest = MIGRATIONS.len();
    if version(db)? == latest {
        return Ok(());
    }

    // Someone else may be doing the same, so wait for them and look again.
    let changes = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let missing = MIGRATIONS.get(version(&changes)?..).ok_or(Error::TooNew)?;
    for migration in missing {
        changes.execute_batch(migration)?;
    }
    changes.pragma_update(None, "user_version", latest)?;
    Ok(changes.commit()?)
}

fn forget(db: &Transaction<'_>, path: &Path) -> Result<(), Error> {
    db.prepare_cached("DELETE FROM file WHERE path = ?")?
        .execute([path.as_os_str().as_bytes()])?;
    Ok(())
}

fn save(db: &Transaction<'_>, record: &Record) -> Result<(), Error> {
    // This also removes the old details and tags.
    forget(db, &record.path)?;

    let error = match &record.content {
        Content::Unreadable(error) => Some(error),
        _ => None,
    };
    let id = db
        .prepare_cached(
            "INSERT INTO file (path, size, modified, changed, reader, error)
             VALUES (:path, :size, :modified, :changed, :reader, :error)",
        )?
        .insert(named_params! {
            ":path": record.path.as_os_str().as_bytes(),
            ":size": record.stamp.size,
            ":modified": record.stamp.modified,
            ":changed": record.stamp.changed,
            ":reader": READER,
            ":error": error,
        })?;

    let Content::Audio(audio, tags) = &record.content else {
        return Ok(());
    };
    db.prepare_cached(
        "INSERT INTO audio VALUES (:file, :codec, :sample_rate, :bit_depth, :channels,
             :duration, :md5, :has_picture, :has_id3)",
    )?
    .execute(named_params! {
        ":file": id,
        ":codec": codec_name(audio.codec),
        ":sample_rate": audio.sample_rate,
        ":bit_depth": audio.bit_depth,
        ":channels": audio.channels,
        ":duration": i64::try_from(audio.duration.as_nanos()).unwrap_or(i64::MAX),
        ":md5": audio.md5,
        ":has_picture": audio.has_picture,
        ":has_id3": audio.has_stray_id3,
    })?;

    let mut insert = db.prepare_cached("INSERT INTO tag VALUES (?, ?, ?, ?)")?;
    for (position, entry) in tags.entries().iter().enumerate() {
        let (name, value) = match entry {
            Entry::Field { name, value } => (Some(&**name), value.as_bytes()),
            Entry::Malformed(bytes) => (None, &bytes[..]),
        };
        insert.execute(params![id, position, name, value])?;
    }
    Ok(())
}

fn save_made(
    db: &Transaction<'_>,
    output: &Path,
    made: &Made,
    is_pending: bool,
) -> Result<(), Error> {
    db.prepare_cached(
        "INSERT OR REPLACE INTO made VALUES (:output, :is_pending, :source, :method,
             :version, :identity, :size, :modified, :changed)",
    )?
    .execute(named_params! {
        ":output": output.as_os_str().as_bytes(),
        ":is_pending": is_pending,
        ":source": made.origin.source.as_os_str().as_bytes(),
        ":method": method_name(made.origin.method),
        ":version": made.origin.version.0,
        ":identity": made.origin.identity.0,
        ":size": made.stamp.size,
        ":modified": made.stamp.modified,
        ":changed": made.stamp.changed,
    })?;
    Ok(())
}

fn path(row: &Row<'_>, column: &str) -> rusqlite::Result<PathBuf> {
    let path = row.get_ref(column)?.as_blob()?;
    Ok(PathBuf::from(OsStr::from_bytes(path)))
}

fn stamp(row: &Row<'_>) -> rusqlite::Result<Stamp> {
    Ok(Stamp {
        size: row.get("size")?,
        modified: row.get("modified")?,
        changed: row.get("changed")?,
    })
}

/// Which file a tag belongs to, and the tag.
type FileTag = (i64, Result<Entry, Error>);

/// Reuses `names`, because there are only a few different ones.
fn tag(row: &Row<'_>, names: &mut HashSet<Arc<str>>) -> rusqlite::Result<FileTag> {
    let value: Vec<u8> = row.get("value")?;
    let entry = match row.get_ref("name")?.as_str_or_null()? {
        Some(name) => {
            let name = names.get(name).cloned().unwrap_or_else(|| {
                let name = Arc::from(name);
                names.insert(Arc::clone(&name));
                name
            });
            String::from_utf8(value)
                .map(|value| Entry::Field { name, value })
                .map_err(|_| Error::Damaged("a tag isn't text"))
        }
        None => Ok(Entry::Malformed(value)),
    };
    Ok((row.get("file")?, entry))
}

fn audio(row: &Row<'_>, codec: &str) -> Result<Audio, Error> {
    let codec = CODECS
        .into_iter()
        .find(|&known| codec_name(known) == codec)
        .ok_or(Error::Damaged("unknown codec"))?;
    Ok(Audio {
        codec,
        sample_rate: row.get("sample_rate")?,
        bit_depth: row.get("bit_depth")?,
        channels: row.get("channels")?,
        duration: Duration::from_nanos(row.get("duration")?),
        md5: row.get("md5")?,
        has_picture: row.get("has_picture")?,
        has_stray_id3: row.get("has_id3")?,
    })
}

const CODECS: [Codec; 12] = [
    Codec::Flac,
    Codec::Alac,
    Codec::Pcm,
    Codec::WavPack,
    Codec::MonkeysAudio,
    Codec::Dsd,
    Codec::Mp3,
    Codec::Aac,
    Codec::Opus,
    Codec::Vorbis,
    Codec::Speex,
    Codec::Musepack,
];

/// The name in the database. Never change one, or old indexes stop working.
const fn codec_name(codec: Codec) -> &'static str {
    match codec {
        Codec::Flac => "flac",
        Codec::Alac => "alac",
        Codec::Pcm => "pcm",
        Codec::WavPack => "wavpack",
        Codec::MonkeysAudio => "ape",
        Codec::Dsd => "dsd",
        Codec::Mp3 => "mp3",
        Codec::Aac => "aac",
        Codec::Opus => "opus",
        Codec::Vorbis => "vorbis",
        Codec::Speex => "speex",
        Codec::Musepack => "musepack",
    }
}

const METHODS: [Method; 3] = [Method::Opus, Method::Avif, Method::Copy];

/// The name in the database. Never change one, or the whole copy is made again.
const fn method_name(method: Method) -> &'static str {
    match method {
        Method::Opus => "opus",
        Method::Avif => "avif",
        Method::Copy => "copy",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_an_index_from_the_future() {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "user_version", 1000).unwrap();
        assert!(matches!(Index::prepare(db), Err(Error::TooNew)));
    }

    #[test]
    fn a_new_reader_reads_everything_again() {
        let mut index = Index::in_memory().unwrap();
        let record = Record {
            path: "a".into(),
            stamp: Stamp {
                size: 1,
                modified: 2,
                changed: 3,
            },
            content: Content::Other,
        };
        index.save(std::slice::from_ref(&record)).unwrap();
        assert_eq!(index.stamps().unwrap()[Path::new("a")], record.stamp);
        index.db.execute("UPDATE file SET reader = 0", []).unwrap();
        assert_eq!(index.stamps().unwrap()[Path::new("a")], Stamp::UNKNOWN);
    }
}
