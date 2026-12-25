//! Converts real files in a temporary library.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use recension_engine::Engine;
use recension_engine::config::{Config, FirstPage, Theme};
use recension_engine::convert::Prepared;
use recension_engine::core::convert::Reason;
use recension_engine::core::names::DEFAULT_TEMPLATE;
use recension_engine::core::problem::ProblemKind;
use recension_testkit::flac::Flac;
use tempfile::TempDir;

use unreliable::files_in;

#[expect(dead_code, reason = "other tests need the rest")]
mod unreliable;

const ALAC: &[u8] = include_bytes!("../../tags/tests/silence/alac.m4a");

struct Setup {
    folder: TempDir,
    engine: Engine,
}

impl Setup {
    /// One album with a bit of everything, and one that's fine.
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        let path = |name: &str| folder.path().join(name);
        fs::create_dir(path("music")).unwrap();
        let config = Config {
            library: path("music"),
            index: path("index.db"),
            covers: path("covers"),
            musicbrainz: path("musicbrainz"),
            last_page: path("last-page"),
            data: path("home"),
            first_page: FirstPage::default(),
            theme: Theme::default(),
            lossy_copy: None,
            lossy_bitrate: 96,
            name_template: DEFAULT_TEMPLATE.to_owned(),
            name_replacements: BTreeMap::new(),
            trash_originals: false,
            import: path("import"),
            countries: Vec::new(),
        };
        let engine = Engine::new(config).unwrap();
        let setup = Self { folder, engine };
        setup.write("A/1.flac", &song("One", 96_000).build());
        setup.write("A/2.m4a", ALAC);
        setup.write("A/3.flac", &song("Three", 44_100).build());
        setup.write("A/1.lrc", b"[00:01.00]one");
        setup.write("A/cover.jpg", b"picture");
        setup.write("B/1.flac", &song("Fine", 44_100).build());
        setup
    }

    fn path(&self, path: impl AsRef<Path>) -> PathBuf {
        self.folder.path().join("music").join(path)
    }

    fn write(&self, path: &str, content: &[u8]) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn plan(&self, wanted: Option<&[&str]>) -> Prepared {
        let wanted: Option<HashSet<_>> =
            wanted.map(|wanted| wanted.iter().map(PathBuf::from).collect());
        self.engine.plan_convert(wanted).finish().unwrap().unwrap()
    }

    fn trash(&self) -> Vec<Vec<u8>> {
        let trash = self.folder.path().join("home/Trash/files");
        if !trash.exists() {
            return Vec::new();
        }
        files_in(&trash).into_values().collect()
    }
}

/// One second of noise, with a picture inside.
fn song(title: &str, sample_rate: u32) -> Flac {
    let mut state = 1_u32;
    let samples: Vec<_> = (0..sample_rate)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            i32::from((state >> 16) as i16) / 4
        })
        .collect();
    let song = Flac {
        sample_rate,
        channels: 1,
        ..Flac::default()
    };
    song.comments([format!("TITLE={title}"), "ALBUM=A".to_owned()])
        .image(3, b"front")
        .sound(&samples)
}

#[test]
fn converts_songs_and_keeps_the_rest() {
    let setup = Setup::new();
    let before = files_in(&setup.path(""));
    let plan = setup.plan(None);
    assert_eq!(files_in(&setup.path("")), before);
    let totals = plan.totals();
    assert_eq!((totals.albums, totals.songs, totals.waiting), (2, 2, 0));
    let summary = plan.run().finish().unwrap();
    assert_eq!(summary.failures, []);
    assert_eq!(summary.imported, [0, 1]);
    drop(plan);

    let mut after = files_in(&setup.path(""));
    for (old, new) in [("A/1.flac", "A/1.flac"), ("A/2.m4a", "A/2.flac")] {
        let new = after.remove(Path::new(new)).unwrap();
        let old = &before[Path::new(old)];
        assert!(setup.trash().contains(old), "the original is in the trash");
        let read = |file: &[u8]| recension_tags::read(Cursor::new(file.to_vec())).unwrap();
        assert!(read(&new).audio.is_standard_format());
        assert_eq!(read(&new).tags, read(old).tags);
        assert_eq!(read(&new).audio.has_picture, read(old).audio.has_picture);
    }
    let untouched = before.into_iter().filter(|(path, _)| {
        !["A/1.flac", "A/2.m4a"]
            .iter()
            .any(|old| path == Path::new(old))
    });
    assert_eq!(after, untouched.collect());
    assert_eq!(setup.trash().len(), 2);

    let library = setup.engine.library().unwrap();
    assert_eq!(library.count(ProblemKind::Format), 0);
    assert_eq!(library.tracks().len(), 4);
    let plan = setup.plan(None);
    assert_eq!((plan.albums(), plan.left_out()), (&[][..], &[][..]));
}

#[test]
fn an_album_with_a_damaged_song_stays() {
    let setup = Setup::new();
    let mut damaged = song("Two", 96_000).build();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 1;
    setup.write("A/4.flac", &damaged);
    setup.write(
        "C/1.flac",
        &song("Other", 88_200).comments(["ALBUM=C"]).build(),
    );
    let before = files_in(&setup.path("A"));
    let plan = setup.plan(Some(&["A/1.flac", "A/4.flac", "C/1.flac"]));
    let summary = plan.run().finish().unwrap();
    assert_eq!(summary.imported.len(), 1);
    assert!(summary.failures[0].1.contains("4.flac"), "{summary:?}");
    assert_eq!(files_in(&setup.path("A")), before);
}

#[test]
fn leaves_a_song_that_changed_after_the_plan() {
    let setup = Setup::new();
    let plan = setup.plan(Some(&["A/1.flac"]));
    let edited = song("Edited", 96_000).build();
    setup.write("A/1.flac", &edited);
    let summary = plan.run().finish().unwrap();
    assert!(summary.imported.is_empty());
    assert_eq!(fs::read(setup.path("A/1.flac")).unwrap(), edited);
    assert_eq!(setup.trash(), Vec::<Vec<u8>>::new());
}

#[test]
fn only_one_can_change_the_library() {
    let setup = Setup::new();
    let plan = setup.plan(None);
    assert!(setup.engine.plan_convert(None).finish().is_err());
    drop(plan);
    setup.write("A/2.flac", &song("In the way", 44_100).build());
    let plan = setup.plan(None);
    let reason = Reason::Taken("A/2.flac".into());
    assert_eq!(plan.left_out(), [("A/2.m4a".into(), reason)]);
}
