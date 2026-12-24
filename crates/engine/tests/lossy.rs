//! Updates lossy copies in temporary folders, and interrupts that at every step.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind, panic_any};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use recension_engine::core::library::Library;
use recension_engine::core::lossy::{Leftover, Plan, Settings, Situation, plan};
use recension_engine::core::tags::Key;
use recension_engine::files::Disk;
use recension_engine::lossy::encode::{Encode, Encoded, Song, SongPicture};
use recension_engine::lossy::run::{Error, Event, Run, Summary, recover};
use recension_engine::lossy::target::{Content, Folder, Target};
use recension_engine::scan::{Options, scan};
use recension_index::{Index, Stamp};
use recension_testkit::flac::Flac;
use tempfile::TempDir;

type Files = BTreeMap<PathBuf, Vec<u8>>;

/// Puts everything it gets into the result, so that tests can look at it.
#[derive(Default)]
struct FakeEncoder {
    /// Fails for songs with this title.
    damaged: &'static str,
    /// Set by the first song.
    has_started: AtomicBool,
}

impl Encode for FakeEncoder {
    fn song(&self, song: Song<'_>) -> Result<Encoded, String> {
        self.has_started.store(true, Ordering::Relaxed);
        let title = song.tags.first(Key::Title).unwrap().to_owned();
        assert_ne!(title, "Panic");
        if title == self.damaged {
            return Err("damaged".into());
        }
        let picture = match &song.picture {
            SongPicture::SmallOf(cover) => String::from_utf8_lossy(cover).into_owned(),
            other => format!("{other:?}"),
        };
        Ok(Encoded {
            content: format!("opus {title} {picture}").into(),
            picture_error: None,
        })
    }

    fn cover(&self, content: &[u8]) -> Result<Vec<u8>, String> {
        Ok([b"avif ", content].concat())
    }
}

/// How a run gets interrupted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interruption {
    Before,
    /// After half of a file was written, or after any other step.
    After,
}

/// The payload of the panic that stands for a crash or a power cut.
struct Crash;

struct Unreliable {
    folder: Folder,
    /// Steps until the interruption.
    left: Cell<usize>,
    interruption: Option<Interruption>,
    /// This always fails.
    broken: Option<&'static str>,
}

impl Unreliable {
    fn step<R>(&self, name: &str, step: impl FnOnce() -> io::Result<R>) -> io::Result<R> {
        if self.broken == Some(name) {
            return Err(io::Error::other("broken"));
        }
        let is_last = self.interruption.is_some() && self.left.get() == 0;
        if is_last && self.interruption == Some(Interruption::Before) {
            panic_any(Crash);
        }
        let result = step();
        if is_last {
            panic_any(Crash);
        }
        self.left.set(self.left.get().saturating_sub(1));
        result
    }
}

impl Target for Unreliable {
    fn stamp(&self, file: &Path) -> io::Result<Option<Stamp>> {
        self.folder.stamp(file)
    }

    fn create(&self, file: &Path, content: &mut Content<'_>) -> io::Result<Stamp> {
        self.step("create", || {
            if self.left.get() == 0 && self.interruption == Some(Interruption::After) {
                return self.folder.create(file, &mut Content::Bytes(b"hal"));
            }
            self.folder.create(file, content)
        })
    }

    fn is_same(&self, file: &Path, content: &mut dyn Read) -> io::Result<bool> {
        self.folder.is_same(file, content)
    }

    fn rename(&self, from: &Path, to: &Path, replace: bool) -> io::Result<()> {
        self.step("rename", || self.folder.rename(from, to, replace))
    }

    fn trash(&self, file: &Path) -> io::Result<()> {
        self.step("trash", || self.folder.trash(file))
    }

    fn delete(&self, file: &Path) -> io::Result<()> {
        self.step("delete", || self.folder.delete(file))
    }

    fn delete_folder(&self, folder: &Path) -> io::Result<()> {
        self.step("delete_folder", || self.folder.delete_folder(folder))
    }

    fn sync(&self, folder: &Path) -> io::Result<()> {
        self.step("sync", || self.folder.sync(folder))
    }

    fn clean_up(&self) -> io::Result<()> {
        self.step("clean_up", || self.folder.clean_up())
    }
}

struct Setup {
    folder: TempDir,
    encoder: FakeEncoder,
    target: Unreliable,
    events: Vec<Event>,
}

/// Everything from before a run.
struct Before {
    plan: Plan,
    copy: HashMap<PathBuf, Stamp>,
    library: Library,
}

impl Setup {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        for name in ["music", "copy", "home"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        let target = Unreliable {
            folder: Folder::new(folder.path().join("copy"), Some(folder.path().join("home"))),
            left: Cell::new(0),
            interruption: None,
            broken: None,
        };
        Self {
            folder,
            encoder: FakeEncoder::default(),
            target,
            events: Vec::new(),
        }
    }

    fn path(&self, path: &str) -> PathBuf {
        self.folder.path().join(path)
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn song(&self, path: &str, title: &str) {
        let song = Flac::default().comments([format!("TITLE={title}")]);
        self.write(path, song.build());
    }

    fn rename(&self, from: &str, to: &str) {
        let to = self.path(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::rename(self.path(from), to).unwrap();
    }

    fn remove(&self, path: &str) {
        fs::remove_file(self.path(path)).unwrap();
    }

    fn index(&self) -> Index {
        Index::open(&self.path("index.db")).unwrap()
    }

    fn prepare(&self, index: &mut Index) -> Before {
        let never = AtomicBool::new(false);
        let disk = Disk::new(self.path("music"));
        scan(&disk, index, Options::default(), |_| (), &never).unwrap();
        recover(index, &self.target).unwrap();
        let copy: HashMap<_, _> = files_in(&self.path("copy"))
            .into_keys()
            .map(|file| {
                let stamp = self.target.stamp(&file).unwrap().unwrap();
                (file, stamp)
            })
            .collect();
        let everything = index.load().unwrap();
        let library = Library::new(
            everything.tracks,
            everything.other_files,
            everything.unreadable,
        );
        let plan = plan(&Situation {
            library: &library,
            files: &index.stamps().unwrap(),
            unreadable_folders: &[],
            copy: &copy,
            made: &index.made().unwrap(),
            settings: Settings::default(),
        })
        .unwrap();
        Before {
            plan,
            copy,
            library,
        }
    }

    fn run(&mut self, index: &mut Index, before: Before) -> Result<Summary, Error> {
        let tracks = before.library.tracks().iter();
        let run = Run {
            library: &Disk::new(self.path("music")),
            target: &self.target,
            encoder: &self.encoder,
            copy: &before.copy,
            tags: &tracks
                .map(|track| (track.track.path.as_path(), &track.track.tags))
                .collect(),
            settings: Settings::default(),
            threads: 2,
        };
        self.events.clear();
        let never = AtomicBool::new(false);
        run.run(before.plan, index, |event| self.events.push(event), &never)
    }

    fn update(&mut self) -> Summary {
        let mut index = self.index();
        let before = self.prepare(&mut index);
        self.run(&mut index, before).unwrap()
    }

    fn copy(&self) -> Files {
        files_in(&self.path("copy"))
    }

    fn trash(&self) -> Files {
        files_in(&self.path("home/Trash/files"))
    }

    fn assert_up_to_date(&self) {
        let before = self.prepare(&mut self.index());
        assert_eq!(before.plan.actions, []);
        assert_eq!(before.plan.forget, <[PathBuf; 0]>::default());
    }
}

fn files_in(folder: &Path) -> Files {
    let mut files = Files::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(current) = folders.pop() {
        for entry in fs::read_dir(current).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let name = path.strip_prefix(folder).unwrap().to_owned();
                files.insert(name, fs::read(path).unwrap());
            }
        }
    }
    files
}

fn files(expected: &[(&str, &str)]) -> Files {
    expected
        .iter()
        .map(|&(path, content)| (path.into(), content.into()))
        .collect()
}

#[test]
fn makes_a_copy_and_keeps_it_up_to_date() {
    let mut setup = Setup::new();
    setup.song("music/a/1.flac", "One");
    setup.song("music/a/2.flac", "Two");
    setup.song("music/b/3.flac", "Three");
    setup.write("music/a/cover.jpg", "picture");
    setup.write("music/a/back.jpg", "useless");
    setup.write("music/a/1.lrc", "la la");
    let music = files_in(&setup.path("music"));

    let summary = setup.update();
    let expected = [
        ("a/1.lrc", "la la"),
        ("a/1.opus", "opus One picture"),
        ("a/2.opus", "opus Two picture"),
        ("a/cover.avif", "avif picture"),
        ("b/3.opus", "opus Three None"),
    ];
    assert_eq!(setup.copy(), files(&expected));
    assert_eq!((summary.encoded, summary.copied), (4, 1));
    assert_eq!(setup.events.len(), 5);
    let last = setup.events.last().unwrap();
    assert_eq!((last.done, last.total), (5, 5));
    setup.assert_up_to_date();
    assert_eq!(setup.update(), Summary::default());

    setup.rename("music/a/1.flac", "music/c/One.flac");
    setup.rename("music/a/1.lrc", "music/c/One.lrc");
    setup.song("music/a/2.flac", "Another");
    setup.remove("music/b/3.flac");
    let summary = setup.update();
    let expected = [
        ("a/2.opus", "opus Another picture"),
        ("a/cover.avif", "avif picture"),
        ("c/One.lrc", "la la"),
        // It lost its cover, so it had to be encoded again.
        ("c/One.opus", "opus One None"),
    ];
    assert_eq!(setup.copy(), files(&expected));
    assert_eq!((summary.moved, summary.deleted), (1, 2));
    assert!(!setup.path("copy/b").exists());
    assert_eq!(setup.trash(), Files::new());
    setup.assert_up_to_date();
    assert_eq!(music[Path::new("a/cover.jpg")], b"picture");
}

/// Changes a bit of everything. After that, updating needs every kind of action.
fn setup_with_changes() -> Setup {
    let mut setup = Setup::new();
    for number in 1..=5 {
        setup.song(&format!("music/a/{number}.flac"), &format!("Song {number}"));
    }
    setup.write("music/a/gone.mp3", "the last one");
    setup.write("music/a/moved.mp3", "moving");
    setup.write("music/a/changed.lrc", "la");
    setup.update();

    setup.rename("music/a/1.flac", "music/b/1.flac");
    setup.rename("music/a/moved.mp3", "music/b/moved.mp3");
    setup.song("music/a/2.flac", "Different");
    setup.write("music/a/changed.lrc", "la la la");
    setup.remove("music/a/3.flac");
    setup.remove("music/a/gone.mp3");
    setup.song("music/a/new.flac", "New");
    // Someone else has been in the copy.
    setup.write("copy/a/4.opus", "edited by someone");
    setup.write("copy/a/new.opus", "in the way");
    setup.write("copy/strange/file", "who knows");
    setup
}

#[test]
fn survives_an_interruption_at_every_step() {
    let mut expected = setup_with_changes();
    let summary = expected.update();
    assert_eq!(summary.failures, []);
    assert_eq!(expected.trash().len(), 4);
    expected.assert_up_to_date();

    // Don't print hundreds of panics.
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !info.payload().is::<Crash>() {
            print(info);
        }
    }));

    for interruption in [Interruption::Before, Interruption::After] {
        for steps in 0.. {
            let mut setup = setup_with_changes();
            let music = files_in(&setup.path("music"));
            let mut index = setup.index();
            let before = setup.prepare(&mut index);
            setup.target.interruption = Some(interruption);
            setup.target.left.set(steps);
            let result = catch_unwind(AssertUnwindSafe(|| setup.run(&mut index, before)));
            drop(index);
            setup.target.interruption = None;
            let what = format!("{interruption:?} step {steps}");

            // Nothing that we can't make again may ever be missing.
            let everything: Vec<_> = setup
                .copy()
                .into_values()
                .chain(setup.trash().into_values())
                .collect();
            for precious in [
                "the last one",
                "edited by someone",
                "in the way",
                "who knows",
            ] {
                let is_there = everything
                    .iter()
                    .any(|content| content == precious.as_bytes());
                assert!(is_there, "{what}: {precious} is gone");
            }

            setup.update();
            assert_eq!(setup.copy(), expected.copy(), "{what}");
            // It knows what it did, so nothing else ends up in here.
            assert_eq!(setup.trash(), expected.trash(), "{what}");
            assert_eq!(files_in(&setup.path("music")), music, "{what}");
            setup.assert_up_to_date();
            if result.is_ok() {
                assert!(steps > 20, "only {steps} steps");
                break;
            }
        }
    }
}

#[test]
fn leaves_files_alone_that_changed_since_the_plan() {
    let mut setup = setup_with_changes();
    let mut index = setup.index();
    let before = setup.prepare(&mut index);
    for file in [
        "a/2.opus",
        "a/3.opus",
        "a/4.opus",
        "a/gone.mp3",
        "a/moved.mp3",
        "b/1.opus",
    ] {
        setup.write(&format!("copy/{file}"), format!("just saved {file}"));
    }
    let summary = setup.run(&mut index, before).unwrap();
    let copy = setup.copy();
    for file in [
        "a/2.opus",
        "a/3.opus",
        "a/4.opus",
        "a/gone.mp3",
        "a/moved.mp3",
        "b/1.opus",
    ] {
        let expected = format!("just saved {file}");
        assert_eq!(copy[Path::new(file)], expected.as_bytes());
    }
    assert_eq!(summary.failures.len(), 6, "{:?}", summary.failures);
}

#[test]
fn a_damaged_song_changes_nothing() {
    let mut setup = Setup::new();
    setup.song("music/1.flac", "One");
    setup.song("music/2.flac", "Two");
    setup.update();
    setup.song("music/1.flac", "Damaged");
    setup.song("music/3.flac", "Panic");
    setup.rename("music/2.flac", "music/new name.flac");
    setup.song("music/new name.flac", "Damaged");
    setup.encoder.damaged = "Damaged";
    let summary = setup.update();
    assert_eq!(summary.failures.len(), 3);
    assert_eq!(setup.copy(), files(&[("1.opus", "opus One None")]));
    // Usually this would be deleted, but the new one didn't work.
    assert_eq!(setup.trash(), files(&[("2.opus", "opus Two None")]));
    assert_eq!(summary.trashed, [("2.opus".into(), None)]);
}

#[test]
fn does_not_trust_size_and_time_of_a_copy() {
    let mut setup = Setup::new();
    setup.write("music/a.mp3", "one");
    setup.write("music/z.mp3", "z");
    setup.update();
    let time = fs::metadata(setup.path("music/a.mp3")).unwrap().modified();
    setup.remove("music/a.mp3");
    setup.write("music/b.mp3", "two");
    let file = fs::File::options()
        .write(true)
        .open(setup.path("music/b.mp3"));
    file.unwrap().set_modified(time.unwrap()).unwrap();

    let summary = setup.update();
    assert_eq!((summary.moved, summary.copied), (0, 1));
    let expected = files(&[("a.mp3", "one"), ("b.mp3", "two"), ("z.mp3", "z")]);
    assert_eq!(setup.copy(), expected);
    let summary = setup.update();
    let trashed = ("a.mp3".into(), Some(Leftover::Copied));
    assert_eq!(summary.trashed, [trashed]);
    assert_eq!(setup.trash(), files(&[("a.mp3", "one")]));
}

#[test]
fn keeps_files_if_the_trash_is_broken() {
    let mut setup = setup_with_changes();
    let before = setup.copy();
    setup.target.broken = Some("trash");
    let summary = setup.update();
    assert_eq!(summary.trashed, []);
    let copy = setup.copy();
    // The encoded one too, because something has failed.
    for file in [
        "a/4.opus",
        "a/new.opus",
        "a/gone.mp3",
        "strange/file",
        "a/3.opus",
    ] {
        assert_eq!(copy[Path::new(file)], before[Path::new(file)], "{file}");
    }
}

#[test]
fn stops_if_the_disk_is_full() {
    let mut setup = setup_with_changes();
    let before = setup.copy();
    let mut index = setup.index();
    let prepared = setup.prepare(&mut index);
    setup.target.broken = Some("create");
    let error = setup.run(&mut index, prepared).unwrap_err();
    assert!(matches!(error, Error::Write(_)), "{error}");
    let copy = setup.copy();
    for file in ["a/3.opus", "a/gone.mp3", "strange/file"] {
        assert_eq!(copy[Path::new(file)], before[Path::new(file)]);
    }
    setup.target.broken = None;
    assert_eq!(setup.update().failures, []);
    setup.assert_up_to_date();
}

#[test]
fn keeps_what_is_finished_when_cancelled() {
    let mut setup = Setup::new();
    for number in 0..50 {
        setup.song(&format!("music/{number}.flac"), "Song");
    }
    let mut index = setup.index();
    let before = setup.prepare(&mut index);
    let tracks = before.library.tracks().iter();
    let run = Run {
        library: &Disk::new(setup.path("music")),
        target: &setup.target,
        encoder: &setup.encoder,
        copy: &before.copy,
        tags: &tracks
            .map(|track| (track.track.path.as_path(), &track.track.tags))
            .collect(),
        settings: Settings::default(),
        threads: 1,
    };
    // The first song sets this.
    let cancel = &setup.encoder.has_started;
    let summary = run.run(before.plan, &mut index, |_| (), cancel).unwrap();
    assert_eq!(setup.copy().len(), summary.encoded);
    assert!(summary.cancelled);
    assert!((1..5).contains(&summary.encoded), "{summary:?}");
    let rest = setup.update();
    assert_eq!(rest.encoded, 50 - summary.encoded);
    setup.assert_up_to_date();
}

#[test]
fn never_touches_the_library() {
    let mut setup = setup_with_changes();
    let state = |setup: &Setup| -> Vec<_> {
        let music = setup.path("music");
        files_in(&music)
            .into_iter()
            .map(|(path, content)| {
                let metadata = fs::metadata(music.join(&path)).unwrap();
                (path, content, metadata.ctime(), metadata.ctime_nsec())
            })
            .collect()
    };
    let before = state(&setup);
    setup.update();
    assert_eq!(state(&setup), before);
}
