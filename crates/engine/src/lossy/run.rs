//! Carries out a plan.
//!
//! The library and the copy may be on the same HDD, so only one thread touches
//! it. That thread reads several songs into memory, lets the other threads encode
//! them, and then writes the results together.
//!
//! An interruption can come at any time, even as a power cut. So for each batch:
//!
//! 1. Write all files under temporary names, and wait until they are on the disk.
//! 2. Remember in the index what is about to go where.
//! 3. Rename the files.
//! 4. Remember that it's done.
//!
//! After an interruption, [`recover`] can tell which of the files got their final
//! names. Without the second step, they would look like files from someone else.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::{mem, thread};

use recension_core::lossy::{
    Action, Existing, Leftover, Made, Method, Origin, Picture, Plan, Settings,
};
use recension_core::tags::Tags;
use recension_index::{Index, Stamp};

use super::encode::{Encode, Encoded, Song, SongPicture};
use super::target::{Content, Target, WORK};
use crate::files::{Disk, Files};

/// How many files to put in place at once, at most.
const BATCH: usize = 200;

/// How many bytes to keep in memory for the encoders. There can be one more song.
const MEMORY: usize = 1 << 30;

/// Something happened during a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// How many actions are finished.
    pub done: usize,
    /// How many there are.
    pub total: usize,
    /// The file in the copy that was just finished, or that failed.
    pub file: PathBuf,
}

/// What a run did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// How many songs and covers were encoded.
    pub encoded: usize,
    /// How many files were copied as they are.
    pub copied: usize,
    /// How many files moved within the copy.
    pub moved: usize,
    /// How many files that we once encoded were deleted.
    pub deleted: usize,
    /// Files that went to the trash, by where they were in the copy.
    ///
    /// Without a reason, it's a file that we encoded and would have deleted. That's
    /// too risky if something else has failed.
    pub trashed: Vec<(PathBuf, Option<Leftover>)>,
    /// What didn't work, by the file in the copy, and why. The next run tries
    /// again.
    pub failures: Vec<(PathBuf, String)>,
    /// Songs that are fine except for their picture, and why.
    pub without_picture: Vec<(PathBuf, String)>,
    /// Whether the run was stopped early.
    pub cancelled: bool,
}

/// Like `12 encoded, 3 copied`, or `nothing changed`.
impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let counts = [
            (self.encoded, "encoded"),
            (self.copied, "copied"),
            (self.moved, "moved"),
            (self.deleted, "deleted"),
            (self.trashed.len(), "moved to the trash"),
            (self.failures.len(), "failed"),
        ];
        let mut separator = "";
        for (count, what) in counts {
            if count > 0 {
                write!(f, "{separator}{count} {what}")?;
                separator = ", ";
            }
        }
        if separator.is_empty() {
            f.write_str("nothing changed")?;
        }
        Ok(())
    }
}

/// Why a run had to stop. Whatever was finished before stays.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The disk is full or broken.
    #[error("couldn't write to the lossy copy: {0}")]
    Write(#[from] io::Error),
    /// The index can't be used.
    #[error(transparent)]
    Index(#[from] recension_index::Error),
}

/// Finds out what an interrupted run has finished, and deletes the rest.
///
/// # Errors
///
/// If the copy or the index can't be read or changed.
pub fn recover(index: &mut Index, target: &impl Target) -> Result<(), Error> {
    let mut done = Vec::new();
    for (output, made) in index.pending()? {
        let stamp = target.stamp(&output)?;
        if stamp.is_some_and(|stamp| is_same_content(stamp, made.stamp)) {
            done.push((output, made));
        }
    }
    target.clean_up()?;
    Ok(index.settle(&done, &[])?)
}

/// Renaming a file changes the third time.
fn is_same_content(a: Stamp, b: Stamp) -> bool {
    (a.size, a.modified) == (b.size, b.modified)
}

/// Everything a run needs.
#[derive(Debug)]
pub struct Run<'a, T, E> {
    /// The library.
    pub library: &'a Disk,
    /// The folder with the copy.
    pub target: &'a T,
    /// The encoders.
    pub encoder: &'a E,
    /// The state of the copy when the plan was made.
    pub copy: &'a HashMap<PathBuf, Stamp>,
    /// The tags of all songs in the library.
    pub tags: &'a HashMap<&'a Path, &'a Tags>,
    /// How to encode.
    pub settings: Settings,
    /// How many songs to encode at once.
    pub threads: usize,
}

impl<T: Target, E: Encode> Run<'_, T, E> {
    /// Carries out `plan`. This may only happen right after [`recover`] and
    /// making the plan, while no one else works on the copy.
    ///
    /// Stops soon after `cancel` becomes true, and keeps what's finished.
    ///
    /// # Errors
    ///
    /// If it's pointless to continue. If only one file has a problem, that's in
    /// the summary instead.
    pub fn run(
        &self,
        plan: Plan,
        index: &mut Index,
        report: impl FnMut(Event),
        cancel: &AtomicBool,
    ) -> Result<Summary, Error> {
        let mut state = State {
            run: self,
            index,
            total: plan.actions.len(),
            done: 0,
            report,
            cancel,
            summary: Summary::default(),
            numbers: 0,
        };
        state.index.settle(&[], &plan.forget)?;

        let (mut moves, mut makes, mut removals) = (Vec::new(), Vec::new(), Vec::new());
        for action in plan.actions {
            match action {
                Action::Move {
                    from,
                    to,
                    origin,
                    existing,
                } => moves.push((from, to, origin, existing)),
                Action::Make {
                    output,
                    origin,
                    picture,
                    existing,
                } => makes.push(Make {
                    output,
                    origin,
                    picture,
                    existing,
                }),
                Action::Delete(file) => removals.push((file, None)),
                Action::Trash(file, reason) => removals.push((file, Some(reason))),
            }
        }
        let result = state
            .move_files(moves, &mut makes)
            .and_then(|()| state.make_files(makes))
            .and_then(|()| state.remove_files(removals));
        let clean = self.target.clean_up();
        result?;
        clean?;
        state.summary.cancelled = state.is_cancelled();
        Ok(state.summary)
    }
}

struct State<'a, T, E, R> {
    run: &'a Run<'a, T, E>,
    index: &'a mut Index,
    total: usize,
    done: usize,
    report: R,
    cancel: &'a AtomicBool,
    summary: Summary,
    /// The last number for a job or a temporary file.
    numbers: usize,
}

/// See [`Action::Make`].
struct Make {
    output: PathBuf,
    origin: Origin,
    picture: Picture,
    existing: Existing,
}

/// A file that only needs its final name.
struct Ready {
    from: PathBuf,
    to: PathBuf,
    made: Made,
    existing: Existing,
    /// Whether it's from elsewhere in the copy, and not a new one.
    is_move: bool,
}

/// Work for the encoders.
enum Job<'a> {
    Song(Song<'a>),
    Cover(Vec<u8>),
}

impl<'a, T: Target, E: Encode, R: FnMut(Event)> State<'a, T, E, R> {
    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn finished(&mut self, file: PathBuf) {
        self.done += 1;
        (self.report)(Event {
            done: self.done,
            total: self.total,
            file,
        });
    }

    fn failed(&mut self, file: PathBuf, error: String) {
        self.summary.failures.push((file.clone(), error));
        self.finished(file);
    }

    fn move_files(
        &mut self,
        moves: Vec<(PathBuf, PathBuf, Origin, Existing)>,
        makes: &mut Vec<Make>,
    ) -> Result<(), Error> {
        let mut batch = Vec::new();
        for (from, to, origin, existing) in moves {
            if self.is_cancelled() {
                break;
            }
            match self.check_move(&from, &origin) {
                Ok(Some(stamp)) => batch.push(Ready {
                    from,
                    to,
                    made: Made { origin, stamp },
                    existing,
                    is_move: true,
                }),
                Ok(None) => makes.push(Make {
                    output: to,
                    origin,
                    picture: Picture::None,
                    existing,
                }),
                Err(error) => self.failed(to, error.to_string()),
            }
            if batch.len() == BATCH {
                self.put_in_place(mem::take(&mut batch))?;
            }
        }
        self.put_in_place(batch)
    }

    /// Returns `None` if this is another file than the source.
    fn check_move(&self, from: &Path, origin: &Origin) -> io::Result<Option<Stamp>> {
        let stamp = self.unchanged(from)?;
        if origin.method == Method::Copy {
            let mut source = self.run.library.open(&origin.source)?;
            if !self.run.target.is_same(from, &mut source)? {
                return Ok(None);
            }
        }
        Ok(Some(stamp))
    }

    /// Makes sure that a file in the copy is still as it was for the plan.
    fn unchanged(&self, file: &Path) -> io::Result<Stamp> {
        let now = self.run.target.stamp(file)?;
        now.filter(|_| now.as_ref() == self.run.copy.get(file))
            .ok_or_else(|| io::Error::other("the file in the copy has just been changed"))
    }

    fn make_files(&mut self, makes: Vec<Make>) -> Result<(), Error> {
        let encoder = self.run.encoder;
        let cancel = self.cancel;
        let threads = self.run.threads.max(1);
        let (job_sender, jobs) = mpsc::channel();
        let jobs = Mutex::new(jobs);
        thread::scope(|scope| {
            // The threads end once these are gone, even if this one panics.
            let (job_sender, (outcome_sender, outcomes)) = (job_sender, mpsc::channel());
            for _ in 0..threads {
                let outcome_sender = outcome_sender.clone();
                let jobs = &jobs;
                scope.spawn(move || work(encoder, jobs, &outcome_sender, cancel));
            }
            self.feed(makes, threads, &job_sender, &outcomes)
        })
    }

    /// Reads files for the encoders, and writes what they made.
    fn feed(
        &mut self,
        makes: Vec<Make>,
        threads: usize,
        jobs: &Sender<(usize, Job<'a>)>,
        outcomes: &Receiver<(usize, Outcome)>,
    ) -> Result<(), Error> {
        let mut makes = makes.into_iter();
        let mut encoding: HashMap<usize, (Make, usize)> = HashMap::new();
        let mut memory = 0;
        let mut ready = Vec::new();
        // Songs from one album often need the same one.
        let mut last_cover = None;
        loop {
            while !self.is_cancelled()
                && encoding.len() < 2 * threads
                && memory < MEMORY
                && ready.len() < BATCH
                && let Some(make) = makes.next()
            {
                if make.origin.method == Method::Copy {
                    match self.run.library.open(&make.origin.source) {
                        Ok(mut source) => {
                            ready.push(self.write(make, Content::File(&mut source))?);
                        }
                        Err(error) => self.failed(make.output, error.to_string()),
                    }
                    continue;
                }
                match self.read(&make, &mut last_cover) {
                    Ok(job) => {
                        let size = job.size();
                        memory += size;
                        let number = self.next_number();
                        encoding.insert(number, (make, size));
                        jobs.send((number, job))
                            .expect("the receiver lives longer than this");
                    }
                    Err(error) => self.failed(make.output, error.to_string()),
                }
            }

            // Leave each thread a song to work on while we write.
            let enough = if self.is_cancelled() || makes.len() == 0 {
                0
            } else {
                threads
            };
            while encoding.len() > enough || memory >= MEMORY {
                let (number, outcome) = outcomes
                    .recv()
                    .expect("the threads work until there are no more jobs");
                let (make, size) = encoding.remove(&number).expect("each job has one outcome");
                memory -= size;
                match outcome {
                    Outcome::Cancelled => {}
                    Outcome::Failed(error) => self.failed(make.output, error),
                    Outcome::Encoded(encoded) => {
                        if let Some(error) = encoded.picture_error {
                            let problem = (make.output.clone(), error);
                            self.summary.without_picture.push(problem);
                        }
                        ready.push(self.write(make, Content::Bytes(&encoded.content))?);
                    }
                }
            }
            self.put_in_place(mem::take(&mut ready))?;
            if encoding.is_empty() && (self.is_cancelled() || makes.len() == 0) {
                return Ok(());
            }
        }
    }

    fn read(
        &self,
        make: &Make,
        last_cover: &mut Option<(PathBuf, Arc<Vec<u8>>)>,
    ) -> io::Result<Job<'a>> {
        let read = |path: &Path| {
            let mut content = Vec::new();
            let mut file = self.run.library.open(path)?;
            file.read_to_end(&mut content).map(|_| content)
        };
        let source = &make.origin.source;
        if make.origin.method == Method::Avif {
            return Ok(Job::Cover(read(source)?));
        }
        let picture = match &make.picture {
            Picture::None => SongPicture::None,
            Picture::Small => SongPicture::Small,
            Picture::Full => SongPicture::Full,
            Picture::SmallOf(path) => {
                let cover = match last_cover {
                    Some((last, cover)) if last == path => Arc::clone(cover),
                    _ => Arc::new(read(path)?),
                };
                *last_cover = Some((path.clone(), Arc::clone(&cover)));
                SongPicture::SmallOf(cover)
            }
        };
        let tags = self.run.tags.get(source.as_path());
        Ok(Job::Song(Song {
            content: read(source)?,
            tags: tags.ok_or_else(|| io::Error::other("its tags are unknown"))?,
            picture,
            settings: self.run.settings,
        }))
    }

    fn next_number(&mut self) -> usize {
        self.numbers += 1;
        self.numbers
    }

    /// Writes a file under a temporary name. An error here is about the whole
    /// disk.
    fn write(&mut self, make: Make, mut content: Content<'_>) -> io::Result<Ready> {
        let from = Path::new(WORK).join(self.next_number().to_string());
        let stamp = self.run.target.create(&from, &mut content)?;
        Ok(Ready {
            from,
            to: make.output,
            made: Made {
                origin: make.origin,
                stamp,
            },
            existing: make.existing,
            is_move: false,
        })
    }

    /// Gives files their final names.
    fn put_in_place(&mut self, batch: Vec<Ready>) -> Result<(), Error> {
        if batch.is_empty() {
            return Ok(());
        }
        let pending: Vec<_> = batch
            .iter()
            .map(|ready| (ready.to.clone(), ready.made.clone()))
            .collect();
        self.index.announce(&pending)?;

        let (mut done, mut gone, mut folders) = (Vec::new(), Vec::new(), BTreeSet::new());
        for ready in batch {
            let result = self.rename(&ready);
            // Even after an error, something may already be in the trash.
            add_folders(&mut folders, &ready.to);
            if let Err(error) = result {
                self.summary.failures.push((ready.to, error.to_string()));
                continue;
            }
            if ready.is_move {
                add_folders(&mut folders, &ready.from);
                gone.push(ready.from);
                self.summary.moved += 1;
            } else if ready.made.origin.method == Method::Copy {
                self.summary.copied += 1;
            } else {
                self.summary.encoded += 1;
            }
            done.push((ready.to, ready.made));
        }
        self.sync(&folders)?;
        self.index.settle(&done, &gone)?;
        self.delete_empty_folders(&gone);
        for (file, _) in pending {
            self.finished(file);
        }
        Ok(())
    }

    fn rename(&mut self, ready: &Ready) -> io::Result<()> {
        if ready.existing != Existing::None {
            self.unchanged(&ready.to)?;
        }
        if ready.existing == Existing::Trash {
            self.run.target.trash(&ready.to)?;
            let trashed = (ready.to.clone(), Some(Leftover::Unknown));
            self.summary.trashed.push(trashed);
        }
        let replace = ready.existing == Existing::Replace;
        self.run.target.rename(&ready.from, &ready.to, replace)
    }

    fn remove_files(&mut self, files: Vec<(PathBuf, Option<Leftover>)>) -> Result<(), Error> {
        // If a song was renamed and got damaged as well, what we encoded under its
        // old name may be all that's left.
        let is_safe = self.summary.failures.is_empty();
        let mut files = files.into_iter().peekable();
        while files.peek().is_some() && !self.is_cancelled() {
            let (mut gone, mut folders) = (Vec::new(), BTreeSet::new());
            for (file, reason) in files.by_ref().take(BATCH) {
                if self.is_cancelled() {
                    break;
                }
                let target = self.run.target;
                let result = self.unchanged(&file).and_then(|_| match reason {
                    None if is_safe => target.delete(&file),
                    _ => target.trash(&file),
                });
                if let Err(error) = result {
                    self.failed(file, error.to_string());
                    continue;
                }
                match reason {
                    None if is_safe => self.summary.deleted += 1,
                    _ => self.summary.trashed.push((file.clone(), reason)),
                }
                add_folders(&mut folders, &file);
                gone.push(file.clone());
                self.finished(file);
            }
            self.sync(&folders)?;
            self.index.settle(&[], &gone)?;
            self.delete_empty_folders(&gone);
        }
        Ok(())
    }

    fn sync(&self, folders: &BTreeSet<PathBuf>) -> io::Result<()> {
        for folder in folders {
            match self.run.target.sync(folder) {
                // It couldn't even be created. That's among the failures.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                result => result?,
            }
        }
        Ok(())
    }

    /// Deletes the folders around files that are gone, if nothing else is there.
    fn delete_empty_folders(&self, gone: &[PathBuf]) {
        let mut folders = BTreeSet::new();
        for file in gone {
            add_folders(&mut folders, file);
        }
        // The innermost ones come last. The first is the copy itself.
        for folder in folders.iter().skip(1).rev() {
            // Most aren't empty, and an empty one does no harm.
            let _ = self.run.target.delete_folder(folder);
        }
    }
}

/// Adds all folders around `file`.
fn add_folders(folders: &mut BTreeSet<PathBuf>, file: &Path) {
    folders.extend(file.ancestors().skip(1).map(Path::to_owned));
}

impl Job<'_> {
    fn size(&self) -> usize {
        match self {
            Self::Song(song) => song.content.len(),
            Self::Cover(content) => content.len(),
        }
    }
}

/// What came out of a [`Job`].
enum Outcome {
    Encoded(Encoded),
    Failed(String),
    Cancelled,
}

/// What each encoding thread does.
fn work<E: Encode>(
    encoder: &E,
    jobs: &Mutex<Receiver<(usize, Job<'_>)>>,
    outcomes: &Sender<(usize, Outcome)>,
    cancel: &AtomicBool,
) {
    loop {
        let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok((number, job)) = job else {
            return;
        };
        let outcome = if cancel.load(Ordering::Relaxed) {
            Outcome::Cancelled
        } else {
            encode(encoder, job)
        };
        if outcomes.send((number, outcome)).is_err() {
            return;
        }
    }
}

fn encode<E: Encode>(encoder: &E, job: Job<'_>) -> Outcome {
    // One strange file shouldn't stop everything. The encoder has no state that
    // could be left half finished.
    let result = catch_unwind(AssertUnwindSafe(|| match job {
        Job::Song(song) => encoder.song(song),
        Job::Cover(content) => encoder.cover(&content).map(|content| Encoded {
            content,
            picture_error: None,
        }),
    }));
    match result {
        Ok(Ok(encoded)) => Outcome::Encoded(encoded),
        Ok(Err(error)) => Outcome::Failed(error),
        Err(_) => Outcome::Failed("the encoder crashed".into()),
    }
}
