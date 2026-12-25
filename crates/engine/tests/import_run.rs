//! Imports albums into temporary folders, and interrupts that at every step.

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use recension_core::import::{Content, NewFile};
use recension_core::tags::{Key, Tags};
use recension_core::track::Conversion;
use recension_engine::core as recension_core;
use recension_engine::files::Disk;
use recension_engine::import::run::{
    Album, Error, Event, Prepare, Run, Song, Summary, finish, give_up,
};
use recension_engine::scan::{Options, scan};
use recension_engine::target::{Folder, Target};
use recension_index::{Everything, Index, Stamp};
use recension_testkit::flac::Flac;
use tempfile::TempDir;

use unreliable::{Files, Interruption, Steps, Unreliable, files_in, interrupt};

mod unreliable;

/// Makes a new file from the tags. Fails for songs called "Damaged".
struct FakePrepare;

impl Prepare for FakePrepare {
    fn song(&self, song: Vec<u8>, _: Option<Conversion>, tags: &Tags) -> Result<Vec<u8>, String> {
        assert!(song.starts_with(b"fLaC"));
        let title = tags.first(Key::Title).unwrap();
        if title == "Damaged" {
            return Err("it's damaged".into());
        }
        Ok(new_song(title))
    }
}

fn new_song(title: &str) -> Vec<u8> {
    let comments = [format!("TITLE={title}"), "COMMENT=new".to_owned()];
    Flac::default().comments(comments).build()
}

struct Setup {
    folder: TempDir,
    steps: Rc<Steps>,
    index: Index,
    is_mounted: Cell<bool>,
}

impl Setup {
    /// The library has one album, and "new" isn't in it yet.
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        for name in ["music", "work", "home"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        let mut setup = Self {
            index: Index::open(&folder.path().join("index.db")).unwrap(),
            folder,
            steps: Rc::default(),
            is_mounted: Cell::new(true),
        };
        setup.write("music/Old/1.flac", old_song("One"));
        setup.write("music/Old/2.flac", old_song("Two"));
        setup.write("music/Old/2.lrc", "[00:01.00]old");
        setup.write("music/Old/notes.txt", "from someone else");
        for title in ["One", "Two"] {
            setup.write(&format!("downloads/{title}.flac"), old_song(title));
        }
        setup.write("downloads/log.txt", "a log");
        setup.scan();
        setup
    }

    fn path(&self, path: impl AsRef<Path>) -> PathBuf {
        self.folder.path().join(path)
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn scan(&mut self) -> Everything {
        let disk = Disk::new(self.path("music"));
        let never = AtomicBool::new(false);
        scan(&disk, &mut self.index, Options::default(), |_| (), &never).unwrap();
        self.index.load().unwrap()
    }

    fn target(&self, folder: &str) -> Unreliable {
        Unreliable {
            folder: Folder::new(self.path(folder), Some(self.path("home"))),
            steps: Rc::clone(&self.steps),
        }
    }

    fn stamp(&self, path: &str) -> (PathBuf, Stamp) {
        let path = self.path(path);
        let target = Folder::new("/".into(), None);
        let stamp = target.stamp(&path).unwrap().unwrap();
        (path, stamp)
    }

    /// An album from the downloads, with lyrics for the first song and a cover.
    fn album(&self, folder: &str, titles: &[&str]) -> Album {
        let file = |name: String, content| NewFile {
            path: Path::new(folder).join(name),
            content,
        };
        let mut album = Album {
            title: folder.into(),
            cover: Some(Arc::new(b"picture".into())),
            files: vec![
                file("1.lrc".into(), Content::Lyrics(0)),
                file("cover.jpg".into(), Content::Cover),
            ],
            ..Album::default()
        };
        for (number, title) in titles.iter().enumerate() {
            let (source, stamp) = self.stamp(&format!("downloads/{title}.flac"));
            let mut tags = Tags::default();
            tags.push("TITLE", *title);
            tags.push("LYRICS", "[00:01.00]new");
            album.songs.push(Song {
                source,
                stamp,
                tags,
            });
            let name = format!("{}.flac", number + 1);
            let content = Content::Song(number, None);
            album.files.push(file(name, content));
        }
        album
    }

    /// Replaces the old album, and moves the originals to the trash.
    fn replacement(&self) -> Album {
        let replaced = ["1.flac", "2.flac", "2.lrc"].map(|name| {
            let (_, stamp) = self.stamp(&format!("music/Old/{name}"));
            (Path::new("Old").join(name), stamp)
        });
        let originals = ["One", "Two"].map(|title| self.stamp(&format!("downloads/{title}.flac")));
        Album {
            replaced: replaced.into(),
            originals: originals.into(),
            ..self.album("Old", &["One", "Two"])
        }
    }

    fn run(&mut self, albums: &[Album]) -> Result<Summary, Error> {
        self.run_with(albums, |_| (), &AtomicBool::new(false))
    }

    fn run_with(
        &mut self,
        albums: &[Album],
        report: impl FnMut(Event),
        cancel: &AtomicBool,
    ) -> Result<Summary, Error> {
        let run = Run {
            sources: &self.target("/"),
            work: &self.target("work"),
            library: &self.target("music"),
            prepare: &FakePrepare,
            threads: 2,
        };
        let check = || match self.is_mounted.get() {
            true => Ok(()),
            false => Err(io::ErrorKind::NotFound.into()),
        };
        run.run(albums, &mut self.index, check, report, cancel)
    }

    fn finish(&mut self) -> Result<Vec<(PathBuf, String)>, Error> {
        let (sources, work, library) =
            (self.target("/"), self.target("work"), self.target("music"));
        finish(&mut self.index, &sources, &work, &library)
    }

    fn files(&self, folder: &str) -> Files {
        files_in(&self.path(folder))
    }

    /// The index knows exactly what's there, and nothing is left over.
    fn assert_clean(&mut self, what: &str) {
        assert_eq!(self.files("work"), Files::new(), "{what}");
        assert!(self.index.arriving().unwrap().is_empty(), "{what}");
        assert!(!self.path("music/.recension-unfinished").exists(), "{what}");
        let stamps = self.index.stamps().unwrap();
        let before = sorted(self.index.load().unwrap());
        assert_eq!(before, sorted(self.scan()), "{what}");
        // The third time changes when files come back from the trash.
        for (path, stamp) in self.index.stamps().unwrap() {
            let known = stamps[&path];
            assert_eq!(
                (known.size, known.modified),
                (stamp.size, stamp.modified),
                "{what}"
            );
        }
    }
}

fn sorted(mut everything: Everything) -> Everything {
    everything.tracks.sort_by(|a, b| a.path.cmp(&b.path));
    everything.other_files.sort();
    everything
}

fn old_song(title: &str) -> Vec<u8> {
    Flac::default().comments([format!("TITLE={title}")]).build()
}

fn files(expected: &[(&str, &[u8])]) -> Files {
    let expected = expected.iter();
    expected
        .map(|&(path, content)| (path.into(), content.into()))
        .collect()
}

fn new_album() -> Files {
    files(&[
        ("1.flac", &new_song("One")),
        ("1.lrc", b"[00:01.00]new"),
        ("2.flac", &new_song("Two")),
        ("cover.jpg", b"picture"),
    ])
}

/// What the library has after replacing the old album.
fn replaced() -> Files {
    let mut files = new_album();
    files.insert("notes.txt".into(), b"from someone else".into());
    files
}

#[test]
fn puts_a_new_album_into_the_library() {
    let mut setup = Setup::new();
    let (downloads, old) = (setup.files("downloads"), setup.files("music/Old"));
    let album = setup.album("Artist/New", &["One", "Two"]);
    let mut events = Vec::new();
    let never = AtomicBool::new(false);
    let summary = setup
        .run_with(&[album], |event| events.push(event), &never)
        .unwrap();
    assert_eq!(summary.imported, [0]);
    assert_eq!(summary.failures, []);
    assert_eq!(setup.files("music/Artist/New"), new_album());
    assert_eq!(setup.files("music/Old"), old);
    assert_eq!(setup.files("downloads"), downloads);
    setup.assert_clean("");
    assert_eq!(events[0], Event::Preparing { album: 0 });
    assert!(matches!(
        events[2],
        Event::Prepared {
            done: 2,
            total: 2,
            ..
        }
    ));
    assert_eq!(events[3], Event::MovingIn { album: 0 });
}

#[test]
fn replaces_an_album() {
    let mut setup = Setup::new();
    let old = setup.files("music/Old");
    let album = setup.replacement();
    let summary = setup.run(&[album]).unwrap();
    assert_eq!(summary.imported, [0]);
    assert_eq!(summary.kept_originals, []);
    assert_eq!(setup.files("music/Old"), replaced());
    let trash: Vec<_> = setup.files("home/Trash/files").into_values().collect();
    for name in ["1.flac", "2.flac", "2.lrc"] {
        assert!(trash.contains(&old[Path::new(name)]), "{name}");
    }
    assert_eq!(trash.len(), 5);
    let left = files(&[("log.txt", b"a log")]);
    assert_eq!(setup.files("downloads"), left);
    setup.assert_clean("");
}

#[test]
fn survives_an_interruption_at_every_step() {
    for interruption in [Interruption::Before, Interruption::After] {
        for steps in 0.. {
            let what = format!("{interruption:?} step {steps}");
            let mut setup = Setup::new();
            let (old, downloads) = (setup.files("music/Old"), setup.files("downloads"));
            let album = setup.replacement();
            setup.steps.interruption.set(Some((steps, interruption)));
            let result = interrupt(|| setup.run(&[album]));
            setup.steps.interruption.set(None);

            // Whatever was there still is, in one place or the other.
            let trash: Vec<_> = setup.files("home/Trash/files").into_values().collect();
            let library = setup.files("music/Old");
            for (name, content) in &old {
                let is_there = library.get(name) == Some(content) || trash.contains(content);
                assert!(is_there, "{what}: {name:?} is gone");
            }
            for (name, content) in &downloads {
                let path = setup.path("downloads").join(name);
                let is_there = path.exists() || trash.contains(content);
                assert!(is_there, "{what}: {name:?} is gone");
            }

            // A second interruption while finishing makes no difference.
            setup
                .steps
                .interruption
                .set(Some((steps % 5, interruption)));
            let _ = interrupt(|| setup.finish());
            setup.steps.interruption.set(None);
            assert_eq!(setup.finish().unwrap(), [], "{what}");
            let library = setup.files("music/Old");
            if library == old {
                assert_eq!(setup.files("downloads"), downloads, "{what}");
                assert_eq!(setup.files("home/Trash/files").len(), 0, "{what}");
            } else {
                assert_eq!(library, replaced(), "{what}");
                assert_eq!(setup.files("downloads").len(), 1, "{what}");
                assert_eq!(setup.files("home/Trash/files").len(), 5, "{what}");
            }
            setup.assert_clean(&what);
            if result.is_some() {
                assert_eq!(library, replaced());
                assert!(steps > 20, "only {steps} steps");
                break;
            }
        }
    }
}

#[test]
fn undoes_everything_if_a_step_fails() {
    for steps in 0.. {
        let what = format!("step {steps}");
        let mut setup = Setup::new();
        let (old, downloads) = (setup.files("music"), setup.files("downloads"));
        let album = setup.replacement();
        let interruption = Some((steps, Interruption::Error));
        setup.steps.interruption.set(interruption);
        let result = setup.run(&[album]);
        let was_long_enough = setup.steps.interruption.take().is_none();
        let imported = result
            .as_ref()
            .is_ok_and(|summary| !summary.imported.is_empty());
        if !imported {
            assert_eq!(setup.files("music"), old, "{what}: {result:?}");
            assert_eq!(setup.files("downloads"), downloads, "{what}");
            assert_eq!(setup.files("home/Trash/files").len(), 0, "{what}");
        }
        assert_eq!(setup.finish().unwrap(), [], "{what}");
        if imported {
            assert_eq!(setup.files("music/Old"), replaced(), "{what}");
        }
        setup.assert_clean(&what);
        if !was_long_enough {
            assert!(steps > 20, "only {steps} steps");
            break;
        }
    }
}

#[test]
fn a_damaged_song_only_stops_its_album() {
    let mut setup = Setup::new();
    setup.write("downloads/Damaged.flac", old_song("Damaged"));
    let old = setup.files("music/Old");
    let albums = [
        setup.album("Bad", &["One", "Damaged"]),
        setup.album("Good", &["One", "Two"]),
    ];
    let summary = setup.run(&albums).unwrap();
    assert_eq!(summary.imported, [1]);
    assert_eq!(summary.failures.len(), 1);
    assert!(summary.failures[0].1.contains("Damaged.flac: it's damaged"));
    assert!(!setup.path("music/Bad").exists());
    assert_eq!(setup.files("music/Good"), new_album());
    assert_eq!(setup.files("music/Old"), old);
    setup.assert_clean("");
}

/// The originals of a conversion are in the library themselves. One of them gets another
/// name, and there's nothing else to go back to.
#[test]
fn a_conversion_survives_an_interruption_at_every_step() {
    for interruption in [Interruption::Before, Interruption::After] {
        for steps in 0.. {
            let what = format!("{interruption:?} step {steps}");
            let mut setup = Setup::new();
            setup.write("music/Old/3.wav", old_song("Three"));
            setup.scan();
            let old = setup.files("music/Old");
            let mut album = Album::default();
            let songs = [("1.flac", "1.flac", "One"), ("3.wav", "3.flac", "Three")];
            for (number, (from, to, title)) in songs.into_iter().enumerate() {
                let (source, stamp) = setup.stamp(&format!("music/Old/{from}"));
                let mut tags = Tags::default();
                tags.push("TITLE", title);
                album.songs.push(Song {
                    source,
                    stamp,
                    tags,
                });
                album.files.push(NewFile {
                    path: Path::new("Old").join(to),
                    content: Content::Song(number, None),
                });
                album.replaced.push((Path::new("Old").join(from), stamp));
            }
            setup.steps.interruption.set(Some((steps, interruption)));
            let result = interrupt(|| setup.run(&[album]));
            setup.steps.interruption.set(None);

            let trash = setup.files("home/Trash/files");
            let library = setup.files("music/Old");
            for (name, content) in &old {
                let is_there = library.get(name) == Some(content)
                    || trash.values().any(|trashed| trashed == content);
                assert!(is_there, "{what}: {name:?} is gone");
            }

            assert_eq!(setup.finish().unwrap(), [], "{what}");
            let library = setup.files("music/Old");
            if library == old {
                assert_eq!(setup.files("home/Trash/files").len(), 0, "{what}");
            } else {
                let mut expected = old;
                expected.remove(Path::new("3.wav"));
                expected.insert("1.flac".into(), new_song("One"));
                expected.insert("3.flac".into(), new_song("Three"));
                assert_eq!(library, expected, "{what}");
                assert_eq!(setup.files("home/Trash/files").len(), 2, "{what}");
            }
            setup.assert_clean(&what);
            if result.is_some() {
                assert!(steps > 10, "there are more steps than that");
                break;
            }
        }
    }
}

#[test]
fn notices_when_downloads_change() {
    let mut setup = Setup::new();
    let album = setup.album("New", &["One", "Two"]);
    setup.write("downloads/Two.flac", new_song("Still downloading"));
    let summary = setup.run(&[album]).unwrap();
    assert!(summary.failures[0].1.contains("Two.flac"), "{summary:?}");
    assert!(!setup.path("music/New").exists());
    setup.assert_clean("");
}

#[test]
fn keeps_originals_that_changed_or_have_no_trash() {
    let mut setup = Setup::new();
    let mut album = setup.album("New", &["One", "Two"]);
    let mut log = setup.stamp("downloads/log.txt");
    log.1.modified += 1;
    album.originals = vec![log];
    let summary = setup.run(&[album]).unwrap();
    assert_eq!(summary.imported, [0]);
    assert_eq!(summary.kept_originals.len(), 1);
    assert!(setup.path("downloads/log.txt").exists());

    let mut album = setup.album("Newer", &["One", "Two"]);
    album.originals = vec![setup.stamp("downloads/One.flac")];
    setup.steps.broken.set(Some("trash"));
    let summary = setup.run(&[album]).unwrap();
    assert_eq!(summary.imported, [0]);
    assert_eq!(summary.kept_originals.len(), 1);
    assert!(setup.path("downloads/One.flac").exists());
    setup.assert_clean("");
}

#[test]
fn replaces_nothing_without_a_trash() {
    let mut setup = Setup::new();
    let music = setup.files("music");
    let album = setup.replacement();
    setup.steps.broken.set(Some("trash"));
    let summary = setup.run(&[album]).unwrap();
    assert_eq!(summary.failures.len(), 1);
    assert_eq!(setup.files("music"), music);
    setup.assert_clean("");
}

#[test]
fn never_replaces_unexpected_files() {
    // One appeared since the plan was made.
    let mut setup = Setup::new();
    let album = setup.album("New", &["One", "Two"]);
    setup.write("music/New/2.flac", old_song("Unexpected"));
    let music = setup.files("music");
    let summary = setup.run(&[album]).unwrap();
    assert_eq!(summary.failures.len(), 1);
    assert_eq!(setup.files("music"), music);

    // One that should be replaced isn't what it was.
    let album = setup.replacement();
    setup.write("music/Old/2.lrc", "edited by someone");
    let music = setup.files("music");
    let summary = setup.run(&[album]).unwrap();
    assert_eq!(summary.failures.len(), 1);
    assert_eq!(setup.files("music"), music);
}

#[test]
fn stops_if_the_library_is_gone() {
    let mut setup = Setup::new();
    let music = setup.files("music");
    let album = setup.album("New", &["One", "Two"]);
    setup.is_mounted.set(false);
    assert!(matches!(setup.run(&[album]), Err(Error::NoLibrary(_))));
    assert_eq!(setup.files("music"), music);
    setup.assert_clean("");
}

#[test]
fn can_be_cancelled() {
    let mut setup = Setup::new();
    let albums = ["A", "B"].map(|folder| setup.album(folder, &["One", "Two"]));
    let cancel = AtomicBool::new(false);
    // The first album is on its way already, so it still gets there.
    let report = |event| {
        if event == (Event::MovingIn { album: 0 }) {
            cancel.store(true, Ordering::Relaxed);
        }
    };
    let summary = setup.run_with(&albums, report, &cancel).unwrap();
    assert!(summary.cancelled);
    assert_eq!(summary.imported, [0]);
    assert_eq!(setup.files("music/A"), new_album());
    assert!(!setup.path("music/B").exists());
    setup.assert_clean("");
}

#[test]
fn can_give_up_on_an_interrupted_album() {
    // Stop when one file is there and the others aren't.
    let mut setup = (0..50)
        .find_map(|steps| {
            let mut setup = Setup::new();
            let album = setup.album("New", &["One", "Two"]);
            let interruption = Some((steps, Interruption::After));
            setup.steps.interruption.set(interruption);
            let _ = interrupt(|| setup.run(&[album]));
            setup.steps.interruption.set(None);
            setup.path("music/New").exists().then_some(setup)
        })
        .unwrap();
    assert_eq!(setup.files("music/New").len(), 1);
    setup.write("music/New/2.flac", "in the way");
    assert!(matches!(setup.finish(), Err(Error::Unfinished(_))));
    let (work, library) = (setup.target("work"), setup.target("music"));
    give_up(&mut setup.index, &work, &library).unwrap();
    let left = files(&[("2.flac", b"in the way")]);
    assert_eq!(setup.files("music/New"), left);
    assert_eq!(setup.files("home/Trash/files").len(), 1);
    assert_eq!(setup.files("work"), Files::new());
    assert!(setup.index.arriving().unwrap().is_empty());
}

/// New tags for the old album, with a new lyrics file and another cover.
fn retagging(setup: &Setup) -> Album {
    let stamp = |name: &str| {
        let (path, stamp) = setup.stamp(&format!("music/Old/{name}"));
        (path, Path::new("Old").join(name), stamp)
    };
    let mut album = Album {
        title: "Old".into(),
        ..Album::default()
    };
    for (index, name) in ["1.flac", "2.flac"].into_iter().enumerate() {
        let (source, path, stamp) = stamp(name);
        let mut tags = Tags::default();
        tags.push("TITLE", name);
        album.songs.push(Song {
            source,
            stamp,
            tags,
        });
        let content = Content::Song(index, None);
        album.retagged.push((path.clone(), stamp));
        album.files.push(NewFile { path, content });
    }
    let written = |name: &str| (Path::new("Old").join(name), Arc::new(b"new".to_vec()));
    album.written = ["1.lrc", "2.lrc"].map(written).into();
    let (_, path, stamp) = stamp("2.lrc");
    album.replaced = vec![(path, stamp)];
    album
}

fn retagged() -> Files {
    files(&[
        ("1.flac", &new_song("1.flac")),
        ("1.lrc", b"new"),
        ("2.flac", &new_song("2.flac")),
        ("2.lrc", b"new"),
        ("notes.txt", b"from someone else"),
    ])
}

#[test]
fn new_tags_need_no_trash_for_songs() {
    use std::os::unix::fs::PermissionsExt;
    let mut setup = Setup::new();
    let mode = fs::Permissions::from_mode(0o640);
    fs::set_permissions(setup.path("music/Old/1.flac"), mode.clone()).unwrap();
    let summary = setup.run(&[retagging(&setup)]).unwrap();
    assert_eq!(summary.imported, [0]);
    assert_eq!(setup.files("music/Old"), retagged());
    let trash: Vec<_> = setup.files("home/Trash/files").into_values().collect();
    assert_eq!(trash, [b"[00:01.00]old"]);
    let song = setup.path("music/Old/1.flac").metadata().unwrap();
    assert_eq!(song.permissions().mode() & 0o777, mode.mode());
    setup.scan();
    setup.assert_clean("");
}

#[test]
fn new_tags_survive_an_interruption_at_every_step() {
    for interruption in [Interruption::Before, Interruption::After] {
        for steps in 0.. {
            let what = format!("{interruption:?} step {steps}");
            let mut setup = Setup::new();
            let old = setup.files("music/Old");
            let album = retagging(&setup);
            setup.steps.interruption.set(Some((steps, interruption)));
            let result = interrupt(|| setup.run(&[album]));
            setup.steps.interruption.set(None);

            // Each song is there all the time, and complete.
            let library = setup.files("music/Old");
            for name in ["1.flac", "2.flac"].map(Path::new) {
                let song = &library[name];
                assert!([&old[name], &retagged()[name]].contains(&song), "{what}");
            }
            setup
                .steps
                .interruption
                .set(Some((steps % 5, interruption)));
            let _ = interrupt(|| setup.finish());
            setup.steps.interruption.set(None);
            assert_eq!(setup.finish().unwrap(), [], "{what}");
            let library = setup.files("music/Old");
            assert!(library == old || library == retagged(), "{what}");
            setup.assert_clean(&what);
            if result.is_some() {
                assert_eq!(library, retagged());
                assert!(steps > 15, "only {steps} steps");
                break;
            }
        }
    }
}

#[test]
fn undoes_new_tags_if_a_step_fails() {
    for steps in 0.. {
        let what = format!("step {steps}");
        let mut setup = Setup::new();
        let old = setup.files("music");
        let album = retagging(&setup);
        let interruption = Some((steps, Interruption::Error));
        setup.steps.interruption.set(interruption);
        let result = setup.run(&[album]);
        let was_long_enough = setup.steps.interruption.take().is_none();
        if !result.is_ok_and(|summary| !summary.imported.is_empty()) {
            assert_eq!(setup.files("music"), old, "{what}");
            assert_eq!(setup.files("home/Trash/files").len(), 0, "{what}");
        }
        assert_eq!(setup.finish().unwrap(), [], "{what}");
        setup.assert_clean(&what);
        if !was_long_enough {
            assert!(steps > 15, "only {steps} steps");
            break;
        }
    }
}

#[test]
fn never_loses_what_others_change_in_a_song() {
    // Another program is quicker: before we look, or while we copy.
    for is_late in [false, true] {
        let mut setup = Setup::new();
        let album = retagging(&setup);
        let path = setup.path("music/Old/2.flac");
        let mut old = setup.files("music/Old");
        old.insert("2.flac".into(), old_song("Edited by someone"));
        let edit = move || {
            fs::write(&path, old_song("Edited by someone")).unwrap();
        };
        if is_late {
            setup.steps.before_link.set(Some(Box::new(edit)));
        } else {
            edit();
        }
        let summary = setup.run(&[album]).unwrap();
        assert_eq!(summary.failures.len(), 1, "{is_late}");
        assert!(summary.failures[0].1.contains("just been changed"));
        assert_eq!(setup.files("music/Old"), old, "{is_late}");
    }
}

#[test]
fn giving_up_keeps_every_song() {
    for steps in 0..60 {
        let mut setup = Setup::new();
        let old = setup.files("music/Old");
        let album = retagging(&setup);
        let interruption = Some((steps, Interruption::After));
        setup.steps.interruption.set(interruption);
        let _ = interrupt(|| setup.run(&[album]));
        setup.steps.interruption.set(None);
        let (work, library) = (setup.target("work"), setup.target("music"));
        give_up(&mut setup.index, &work, &library).unwrap();
        let library = setup.files("music/Old");
        for name in ["1.flac", "2.flac"].map(Path::new) {
            let song = &library[name];
            assert!([&old[name], &retagged()[name]].contains(&song), "{steps}");
        }
    }
}
