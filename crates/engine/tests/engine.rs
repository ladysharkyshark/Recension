//! Uses the engine on real files, in a temporary folder.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Cursor;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

use image::{ImageFormat, RgbImage};
use recension_engine::config::{Config, FirstPage, Theme};
use recension_engine::core::library::Filter;
use recension_engine::core::names::DEFAULT_TEMPLATE;
use recension_engine::files::{Disk, Files, Item, ItemKind};
use recension_engine::lossy::{self, Doubt, run::Summary};
use recension_engine::scan::{Event, Options};
use recension_engine::{Engine, Error};
use recension_testkit::flac::Flac;
use tempfile::TempDir;

struct Setup {
    folder: TempDir,
    engine: Engine,
}

fn setup() -> Setup {
    let folder = TempDir::new().unwrap();
    let library = folder.path().join("music");
    fs::create_dir_all(library.join("Album")).unwrap();
    let song = |title| Flac::default().comments([format!("TITLE={title}"), "ALBUM=A".into()]);
    fs::write(library.join("Album/1.flac"), song("One").build()).unwrap();
    fs::write(library.join("Album/2.flac"), song("Two").build()).unwrap();
    fs::write(library.join("Album/1.lrc"), "[00:01.00]La").unwrap();
    fs::write(library.join("Album/broken.flac"), "fLaC").unwrap();
    fs::write(library.join("notes"), "").unwrap();
    symlink(&library, library.join("Album/loop")).unwrap();
    symlink("nowhere", library.join("dangling")).unwrap();

    Setup {
        engine: Engine::new(config(folder.path(), None)).unwrap(),
        folder,
    }
}

fn config(folder: &Path, lossy_copy: Option<PathBuf>) -> Config {
    Config {
        library: folder.join("music"),
        index: folder.join("data/recension/index.db"),
        covers: folder.join("covers"),
        musicbrainz: folder.join("musicbrainz"),
        last_page: folder.join("last-page"),
        name_template: DEFAULT_TEMPLATE.to_owned(),
        name_replacements: BTreeMap::new(),
        trash_originals: false,
        import: folder.join("import"),
        data: folder.join("data"),
        first_page: FirstPage::default(),
        theme: Theme::default(),
        lossy_copy,
        lossy_bitrate: 96,
        countries: Vec::new(),
    }
}

/// The same, with a folder for the lossy copy.
fn setup_lossy() -> (Setup, PathBuf) {
    let Setup { folder, .. } = setup();
    let copy = folder.path().join("copy");
    fs::create_dir(&copy).unwrap();
    let engine = Engine::new(config(folder.path(), Some(copy.clone()))).unwrap();
    (Setup { folder, engine }, copy)
}

/// Every file and folder, with its content and times.
fn everything_in(folder: &Path) -> BTreeMap<PathBuf, (Option<Vec<u8>>, [i64; 4])> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let metadata = path.symlink_metadata().unwrap();
            let times = [
                metadata.mtime(),
                metadata.mtime_nsec(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ];
            if metadata.is_dir() {
                folders.push(path.clone());
            }
            found.insert(path.clone(), (fs::read(path).ok(), times));
        }
    }
    found
}

#[test]
fn scans_real_files_without_touching_them() {
    let Setup { folder, engine } = setup();
    let music = folder.path().join("music");
    let before = everything_in(&music);
    assert!(engine.needs_first_scan().unwrap());

    let scan = engine.scan(Options::default());
    let events: Vec<_> = scan.events().iter().collect();
    let summary = scan.finish().unwrap();
    assert_eq!((summary.files, summary.added), (5, 5));
    assert_eq!(summary.linked_folders, [Path::new("Album/loop")]);
    let last = Event::Reading {
        done: 4,
        total: 5,
        file: "Album/broken.flac".into(),
    };
    assert_eq!(events.last(), Some(&last));

    let library = engine.library().unwrap();
    assert_eq!(library.albums().len(), 1);
    assert_eq!(library.unreadable()[0].path, Path::new("Album/broken.flac"));
    let found = library.find(Filter {
        text: "one",
        problem: None,
    });
    assert_eq!(
        library.tracks()[found.tracks[0]].lyrics,
        [Path::new("Album/1.lrc")]
    );

    assert!(!engine.needs_first_scan().unwrap());
    assert_eq!(engine.scan(Options::default()).finish().unwrap().added, 0);
    assert_eq!(everything_in(&music), before);
}

/// The fake files in `scan.rs` assume that real ones behave like this.
#[test]
fn an_edit_that_hides_itself_still_leaves_a_mark() {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("1.flac");
    let time = SystemTime::UNIX_EPOCH + Duration::new(1_000_000_000, 5);
    let write = |content| {
        fs::write(&file, content).unwrap();
        let written = File::options().write(true).open(&file).unwrap();
        written.set_modified(time).unwrap();
    };
    let stamp = || match Disk::new(folder.path().into()).list(Path::new("")).unwrap()[..] {
        [
            Item {
                kind: ItemKind::File(stamp),
                ..
            },
        ] => stamp,
        ref items => panic!("expected one file, not {items:?}"),
    };

    write("one");
    let before = stamp();
    assert_eq!(before.size, 3);
    assert_eq!(before.modified, 1_000_000_000_000_000_005);

    // Some file systems only update their clock every few milliseconds.
    thread::sleep(Duration::from_millis(50));
    write("two");
    let after = stamp();
    assert_eq!((after.size, after.modified), (before.size, before.modified));
    assert_ne!(after.changed, before.changed);
}

#[test]
fn shows_the_library_while_its_disk_is_gone() {
    let Setup { folder, engine } = setup();
    engine.scan(Options::default()).finish().unwrap();
    fs::rename(folder.path().join("music"), folder.path().join("elsewhere")).unwrap();
    assert!(matches!(
        engine.scan(Options::default()).finish(),
        Err(Error::Scan(_))
    ));
    assert_eq!(engine.library().unwrap().tracks().len(), 2);
}

#[test]
fn refuses_to_put_its_files_into_the_library() {
    let folder = TempDir::new().unwrap();
    let real = folder.path().join("real");
    fs::create_dir(&real).unwrap();
    symlink(&real, folder.path().join("link")).unwrap();
    let engine = |library: &str, index: &str| {
        Engine::new(Config {
            library: folder.path().join(library),
            index: folder.path().join(index),
            covers: folder.path().join("covers"),
            musicbrainz: folder.path().join("musicbrainz"),
            last_page: folder.path().join("last-page"),
            name_template: DEFAULT_TEMPLATE.to_owned(),
            name_replacements: BTreeMap::new(),
            trash_originals: false,
            import: folder.path().join("import"),
            data: folder.path().join("data"),
            first_page: FirstPage::default(),
            theme: Theme::default(),
            lossy_copy: None,
            lossy_bitrate: 96,
            countries: Vec::new(),
        })
    };
    assert!(matches!(
        engine("real", "real/new/index.db"),
        Err(Error::InsideLibrary(_))
    ));
    assert!(engine("real", "link/index.db").is_err());
    assert!(engine("link", "real/index.db").is_err());
    assert!(engine("real", "really/index.db").is_ok());
    assert!(!real.join("new").exists());

    let covers = Engine::new(Config {
        library: real.clone(),
        index: folder.path().join("index.db"),
        covers: real.join("covers"),
        musicbrainz: real.join("musicbrainz"),
        last_page: real.join("last-page"),
        name_template: DEFAULT_TEMPLATE.to_owned(),
        name_replacements: BTreeMap::new(),
        trash_originals: false,
        import: real.join("import"),
        data: real.join("data"),
        first_page: FirstPage::default(),
        theme: Theme::default(),
        lossy_copy: None,
        lossy_bitrate: 96,
        countries: Vec::new(),
    });
    assert!(matches!(covers, Err(Error::InsideLibrary(_))));
}

#[test]
fn dropping_a_scan_stops_it() {
    let Setup {
        engine,
        folder: _folder,
    } = setup();
    drop(engine.scan(Options::default()));
    // Whatever it managed to do, the next one still works.
    engine.scan(Options::default()).finish().unwrap();
    assert_eq!(engine.library().unwrap().tracks().len(), 2);
}

/// Runs the plan with the real encoders. These tests never need the trash, because
/// that would be the one of whoever runs them.
fn update_lossy(engine: &Engine) -> Summary {
    let prepared = engine.plan_lossy().finish().unwrap().unwrap();
    assert_eq!(prepared.plan().removals(), 0);
    prepared.run().finish().unwrap()
}

#[test]
fn makes_a_real_lossy_copy() {
    let (Setup { folder, engine }, copy) = setup_lossy();
    let library = folder.path().join("music");
    let song = Flac::default().comments(["TITLE=One"]);
    let sound = song.clone().sound(&[0; 2 * 44_100]).build();
    fs::write(library.join("Album/1.flac"), sound).unwrap();
    let mut cover = Cursor::new(Vec::new());
    RgbImage::new(30, 30)
        .write_to(&mut cover, ImageFormat::Png)
        .unwrap();
    fs::write(library.join("Album/cover.png"), cover.into_inner()).unwrap();
    let before = everything_in(&library);

    let summary = update_lossy(&engine);
    // The other song has no sound.
    let failed: Vec<_> = summary.failures.iter().map(|(file, _)| file).collect();
    assert_eq!(failed, [Path::new("Album/2.opus")]);
    assert_eq!((summary.encoded, summary.copied), (2, 2));
    let files: Vec<_> = everything_in(&copy).into_keys().collect();
    let expected = [
        "Album",
        "Album/1.lrc",
        "Album/1.opus",
        "Album/cover.avif",
        "notes",
    ];
    assert_eq!(files, expected.map(|file| copy.join(file)));
    let song = fs::read(copy.join("Album/1.opus")).unwrap();
    assert!(song.starts_with(b"OggS"));
    assert!(song.windows(9).any(|part| part == b"TITLE=One"));
    assert_eq!(everything_in(&library), before);

    // Only what failed is tried again.
    let again = update_lossy(&engine);
    assert_eq!((again.encoded, again.copied), (0, 0));
    assert_eq!(again.failures.len(), 1);
}

#[test]
fn refuses_bad_folders_for_the_lossy_copy() {
    let Setup { folder, engine } = setup();
    let error = engine.plan_lossy().finish().unwrap_err();
    assert!(
        matches!(error, Error::Lossy(lossy::Error::NoSetting)),
        "{error}"
    );

    let engine = |path: &str| {
        let copy = folder.path().join(path);
        Engine::new(config(folder.path(), Some(copy)))
    };
    for path in [
        "music",
        "music/copy",
        "",
        "data",
        "data/recension",
        "covers",
    ] {
        let error = engine(path).unwrap_err();
        assert!(
            matches!(error, Error::Lossy(lossy::Error::Overlap(_))),
            "{path}: {error}"
        );
    }
    fs::write(folder.path().join("file"), "").unwrap();
    for path in ["missing", "file"] {
        let error = engine(path).unwrap().plan_lossy().finish().unwrap_err();
        assert!(
            matches!(error, Error::Lossy(lossy::Error::NoFolder { .. })),
            "{error}"
        );
    }
    assert!(!folder.path().join("missing").exists());

    // The link appears after the settings were checked.
    let late = engine("late").unwrap();
    symlink(folder.path().join("music"), folder.path().join("late")).unwrap();
    let error = late.plan_lossy().finish().unwrap_err();
    assert!(
        matches!(error, Error::Lossy(lossy::Error::Overlap(_))),
        "{error}"
    );
}

#[test]
fn only_one_can_update_the_lossy_copy() {
    let (Setup { engine, folder }, _) = setup_lossy();
    let first = engine.plan_lossy().finish().unwrap();
    let error = engine.plan_lossy().finish().unwrap_err();
    assert!(matches!(error, Error::Lossy(lossy::Error::Busy)), "{error}");
    drop(first);
    engine.plan_lossy().finish().unwrap();
    drop(folder);
}

#[test]
fn asks_again_if_something_looks_wrong() {
    let (Setup { folder, engine }, copy) = setup_lossy();
    let doubts = || {
        let prepared = engine.plan_lossy().finish().unwrap();
        prepared.unwrap().doubts()
    };
    assert_eq!(doubts(), []);
    update_lossy(&engine);
    assert_eq!(doubts(), []);

    fs::write(copy.join("holiday.jpg"), "").unwrap();
    let removals = Doubt::RemovesALot {
        removals: 1,
        files: 3,
    };
    assert_eq!(doubts(), [removals]);
    // It isn't mounted anymore.
    fs::remove_dir_all(&copy).unwrap();
    fs::create_dir(&copy).unwrap();
    assert_eq!(doubts(), [Doubt::CopyIsGone]);
    drop(folder);
}

#[test]
fn ignores_the_trash_of_a_disk() {
    let Setup { folder, engine } = setup();
    let trash = folder.path().join("music/.Trash-1000/files");
    fs::create_dir_all(&trash).unwrap();
    fs::write(trash.join("old.flac"), "").unwrap();
    let summary = engine.scan(Options::default()).finish().unwrap();
    assert_eq!(summary.files, 5);
}
