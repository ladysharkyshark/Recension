//! Imports real files into a temporary library, with a pretend internet.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use image::{ImageFormat, RgbImage};
use recension_core::import::Note;
use recension_core::names::DEFAULT_TEMPLATE;
use recension_core::tags::Tags;
use recension_core::track::Audio;
use recension_testkit::flac::Flac;
use recension_web::Answer;
use tempfile::TempDir;

use super::*;
use crate::config::{Config, FirstPage, Theme};
use crate::matching::tests::{FakeWeb, SONGS, SOUVLAKI_JP, SOUVLAKI_US, client, status};

pub(crate) const LYRICS: &str = "[00:00.10]Listen close";

/// Knows lyrics for every song and covers for every release, or nothing.
#[derive(Default)]
pub(crate) struct FakeServers {
    pub(crate) status: u16,
    pub(crate) cover: Vec<u8>,
    pub(crate) requests: RefCell<Vec<String>>,
}

impl Transport for &FakeServers {
    fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<Answer, String> {
        self.requests.borrow_mut().push(url.to_owned());
        let is_song = query.iter().any(|&(name, _)| name == "title");
        Ok(Answer {
            status: self.status,
            retry_after: None,
            body: if is_song {
                LYRICS.into()
            } else {
                self.cover.clone()
            },
        })
    }

    fn wait(&self, _: Duration) {}
}

pub(crate) struct Setup {
    pub(crate) folder: TempDir,
    pub(crate) config: Config,
    pub(crate) music_brainz: Arc<FakeWeb>,
    pub(crate) servers: FakeServers,
}

impl Setup {
    /// The downloads have one album, without lyrics or a cover.
    pub(crate) fn new() -> Self {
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
            countries: vec!["US".to_owned()],
        };
        let setup = Self {
            folder,
            config,
            music_brainz: Arc::new(FakeWeb {
                special: Vec::new(),
                requests: Mutex::default(),
                length: 1000,
            }),
            servers: FakeServers {
                status: 200,
                cover: picture(),
                ..FakeServers::default()
            },
        };
        for (number, title) in SONGS.iter().enumerate() {
            setup.write(&format!("new/Album/{number}.flac"), song(title, 44_100));
        }
        setup.write("new/Album/rip.log", "all good");
        setup
    }

    pub(crate) fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.folder.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    pub(crate) fn engine(&self) -> Engine {
        Engine::new(self.config.clone()).unwrap()
    }

    fn read(&self, folders: &[&str]) -> Result<Import, crate::Error> {
        let folders: Vec<_> = folders
            .iter()
            .map(|folder| self.folder.path().join(folder))
            .collect();
        let never = AtomicBool::new(false);
        let import = self.engine().read_import(&folders, &|_| (), &never)?;
        Ok(import.unwrap())
    }

    /// Reads the downloads and looks everything up.
    fn open(&self) -> Import {
        let mut import = self.read(&["new"]).unwrap();
        let never = AtomicBool::new(false);
        let client = client(&self.music_brainz, &never);
        let web = Web {
            transport: &self.servers,
            cancel: &never,
        };
        let preferences = self.engine().preferences();
        let is_done = look_up_all(&client, &web, &mut import.albums, &preferences, |_| ());
        assert!(is_done);
        import
    }

    pub(crate) fn files(&self, folder: &str) -> Vec<String> {
        let root = self.folder.path().join(folder);
        let mut summary = scan::Summary::default();
        let never = AtomicBool::new(false);
        let found = scan::list(
            &Disk::new(root),
            vec![PathBuf::new()],
            &mut summary,
            &mut |_| (),
            &never,
        );
        let found = found.map(Option::unwrap).unwrap_or_default().into_iter();
        let mut files: Vec<_> = found
            .map(|(path, _)| path.into_os_string().into_string().unwrap())
            .collect();
        files.sort();
        files
    }

    pub(crate) fn new_song(&self, path: &str) -> (Audio, Tags) {
        let file = File::open(self.folder.path().join("music").join(path)).unwrap();
        let contents = recension_tags::read(file).unwrap();
        (contents.audio, contents.tags)
    }
}

fn run(import: &Import) -> run::Summary {
    import.run(&import.plan()).finish().unwrap()
}

/// One second of noise.
pub(crate) fn song(title: &str, sample_rate: u32) -> Vec<u8> {
    let mut state = 1_u32;
    let samples: Vec<_> = (0..sample_rate)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            i32::from((state >> 16) as i16) / 4
        })
        .collect();
    let number = SONGS.iter().position(|known| *known == title);
    let number = number.map_or(9, |number| number + 1);
    let comments = [
        format!("TITLE={title}"),
        format!("TRACKNUMBER={number}"),
        "ALBUM=Souvlaki".to_owned(),
        "ALBUMARTIST=Slowdive".to_owned(),
        "ARTIST=Slowdive".to_owned(),
        "COMMENT=mine".to_owned(),
        format!("Bpm={}", 100 + number),
        "YEAR=2001".to_owned(),
    ];
    let song = Flac {
        sample_rate,
        channels: 1,
        ..Flac::default()
    };
    song.comments(comments).sound(&samples).build()
}

pub(crate) fn picture() -> Vec<u8> {
    let mut content = io::Cursor::new(Vec::new());
    let picture = RgbImage::new(2, 2);
    picture.write_to(&mut content, ImageFormat::Png).unwrap();
    content.into_inner()
}

#[test]
fn imports_an_album() {
    let setup = Setup::new();
    setup.write("new/Album/0.flac", song("Alison", 96_000));
    let downloads = setup.files("new");
    let import = setup.open();
    let album = &import.albums[0];
    assert_eq!(album.questions(), []);
    assert_eq!(album.unanswered, [""; 0]);
    assert_eq!(album.candidate().unwrap().release.id, SOUVLAKI_US);
    let plan = import.plan();
    assert_eq!(plan.albums[0].status, Status::Ready);
    assert_eq!(
        plan.left_out,
        [setup.folder.path().join("new/Album/rip.log")]
    );
    assert!(plan.library.needed > 100_000 && !plan.library.is_short());
    assert_eq!(setup.files("music"), [""; 0]);

    assert_eq!(run(&import).imported, [0]);
    let names = [
        "01 - Alison.flac",
        "01 - Alison.lrc",
        "02 - Machine Gun.flac",
        "02 - Machine Gun.lrc",
        "03 - 40 Days.flac",
        "03 - 40 Days.lrc",
        "cover.png",
    ];
    let names = names.map(|name| format!("Slowdive/(1993) Souvlaki/{name}"));
    assert_eq!(setup.files("music"), names);
    assert_eq!(setup.files("new"), downloads);
    let (audio, tags) = setup.new_song(&names[0]);
    assert_eq!(audio.sample_rate, 48_000);
    assert_eq!(tags.first(Key::AlbumId), Some(SOUVLAKI_US));
    assert_eq!(tags.first(Key::Lyrics), Some(LYRICS));
    assert_eq!(tags.named("COMMENT").collect::<Vec<_>>(), ["mine"]);
    // The index knows it already.
    let library = setup.engine().library().unwrap();
    assert_eq!(library.albums().len(), 1);
    assert_eq!(library.tracks().len(), 3);
    assert_eq!(library.albums()[0].problems, []);
}

#[test]
fn adds_missing_checksums() {
    let setup = Setup::new();
    let mut original = song("Alison", 44_100);
    let md5 = original[26..].first_chunk_mut::<16>().unwrap();
    let md5 = std::mem::take(md5);
    setup.write("new/Album/0.flac", &original);
    let import = setup.open();
    let notes = &import.plan().albums[0].plan.notes;
    assert_eq!(*notes, [Note::NewChecksums(1)]);
    assert_eq!(run(&import).imported, [0]);
    let (audio, _) = setup.new_song("Slowdive/(1993) Souvlaki/01 - Alison.flac");
    assert_eq!(audio.md5, Some(md5));
    let path = setup.folder.path().join("new/Album/0.flac");
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn asks_before_replacing_an_album() {
    let mut setup = Setup::new();
    let first = setup.open();
    run(&first);
    // Only one at a time.
    let busy = setup.read(&["new"]);
    assert!(matches!(busy, Err(crate::Error::Import(Error::Busy))));
    drop(first);
    let old = setup.files("music");

    setup.config.trash_originals = true;
    let mut import = setup.open();
    let plan = import.plan();
    let place = |status: &Status| match status {
        Status::Undecided(questions) => matches!(questions[..], [Question::Place(_)]),
        _ => false,
    };
    assert!(place(&plan.albums[0].status));
    assert_eq!(run(&import), run::Summary::default());

    import.albums[0].answers.duplicate = Some(OnDuplicate::Skip);
    assert_eq!(import.plan().albums[0].status, Status::Skipped);
    import.albums[0].answers.duplicate = Some(OnDuplicate::Replace);
    assert_eq!(run(&import).imported, [0]);
    assert_eq!(setup.files("music"), old);
    // The old files and the originals, with a description for each.
    assert_eq!(setup.files("home/Trash/files").len(), old.len() + 3);
    assert_eq!(setup.files("new"), ["Album/rip.log"]);
}

#[test]
fn works_offline() {
    let mut setup = Setup::new();
    let web = Arc::get_mut(&mut setup.music_brainz).unwrap();
    web.special.push(("", status(400)));
    setup.servers.status = 503;
    let mut import = setup.open();
    let album = &mut import.albums[0];
    assert_eq!(album.unanswered.len(), 2, "{:?}", album.unanswered);
    // It only tried the first song, but several times.
    assert_eq!(setup.servers.requests.borrow().len(), 4);
    let question = Question::Release(Verdict::NoMatch);
    assert_eq!(album.questions(), [question]);
    album.choose(None);
    let plan = import.plan();
    assert_eq!(plan.albums[0].status, Status::Ready);
    assert_eq!(run(&import).imported, [0]);
    let expected = ["01 - Alison", "02 - Machine Gun", "03 - 40 Days"]
        .map(|name| format!("Slowdive/Souvlaki/{name}.flac"));
    assert_eq!(setup.files("music"), expected);
}

#[test]
fn a_damaged_song_stays_outside() {
    let setup = Setup::new();
    let mut damaged = song("Alison", 44_100);
    let middle = damaged.len() / 2;
    damaged[middle] ^= 1;
    setup.write("new/Album/0.flac", damaged);
    let summary = run(&setup.open());
    assert_eq!(summary.imported, [0; 0]);
    assert!(summary.failures[0].1.contains("0.flac"), "{summary:?}");
    assert_eq!(setup.files("music"), [""; 0]);
}

#[test]
fn prefers_what_came_with_the_album() {
    let setup = Setup::new();
    setup.write("new/Album/0.lrc", "[00:00.50]My own");
    setup.write("new/Album/1.txt", "One version");
    setup.write("new/Album/1.lrc", "Another version");
    setup.write("new/Album/scan.png", picture());
    let mut import = setup.open();
    let album = &import.albums[0];
    let scan = setup.folder.path().join("new/Album/scan.png");
    let origin = &album.cover.as_ref().unwrap().origin;
    assert!(matches!(origin, CoverOrigin::File(path, _) if *path == scan));
    assert_eq!(
        album.songs[0].lyrics,
        Lyrics::Own("[00:00.50]My own".into())
    );
    // Those with timestamps are better than both.
    assert_eq!(album.songs[1].lyrics, Lyrics::Online(LYRICS.into()));
    assert_eq!(album.originals().len(), 7);

    import.albums[0].songs[1].lyrics = Lyrics::Ask(vec!["a".into(), "b".into()]);
    assert_eq!(import.albums[0].questions(), [Question::Lyrics(1)]);
}

#[test]
fn keeps_what_someone_wants_to_keep() {
    let setup = Setup::new();
    // This one isn't on the release.
    setup.write("new/Album/9.flac", song("Bonus", 44_100));
    let mut import = setup.open();
    let album = &mut import.albums[0];
    let verdict = album.matches.verdict;
    assert_eq!(album.questions(), [Question::Release(verdict)]);
    album.choose(Some(0));
    let bonus = album.songs.len() - 1;
    let tags = album.tags(bonus);
    assert_eq!(tags.first(Key::Title), Some("Bonus"));
    assert_eq!(tags.first(Key::OriginalDate), Some("1993"));

    let mut before = album.changes(0);
    assert!(before.iter().any(|change| change.name == "DATE"));
    album.kept.insert((0, "DATE"));
    // The year is only outdated if there's a new date.
    before.retain(|change| change.name != "YEAR");
    assert_eq!(album.changes(0), before);
    assert_eq!(album.tags(0).first(Key::Date), None);
    assert_eq!(album.tags(1).first(Key::Date), Some("1993"));

    // Another edition has other credits, but the same place.
    let other = album.matches.candidates.iter();
    let other = other.map(|candidate| candidate.release.id.as_str());
    let japan = other.into_iter().position(|id| id == SOUVLAKI_JP);
    album.choose(japan);
    assert_eq!(album.tags(0).first(Key::AlbumId), Some(SOUVLAKI_JP));
    assert_eq!(import.plan().albums[0].status, Status::Ready);
}

#[test]
fn removes_what_someone_does_not_want() {
    let setup = Setup::new();
    let mut import = setup.open();
    let album = &mut import.albums[0];
    let leftovers = |album: &Album| -> Vec<_> {
        let leftovers = album.leftovers().into_iter();
        leftovers.map(|it| format!("{}: {it}", it.name)).collect()
    };
    let expected = ["COMMENT: mine", "BPM: 101 and 2 other values"];
    assert_eq!(leftovers(album), expected);
    // Nobody can remove the title.
    album.removed = ["BPM", "TITLE", "DATE"].map(str::to_owned).into();
    assert_eq!(leftovers(album), expected);
    // Without a new date, the year isn't outdated.
    album.kept.insert((1, "DATE"));
    assert_eq!(leftovers(album).last().unwrap(), "YEAR: 2001");
    assert_eq!(album.tags(1).named("YEAR").next(), Some("2001"));

    assert_eq!(run(&import).imported, [0]);
    let (_, tags) = setup.new_song("Slowdive/(1993) Souvlaki/01 - Alison.flac");
    assert_eq!(tags.named("BPM").next(), None);
    assert_eq!(tags.named("YEAR").next(), None);
    assert_eq!(tags.named("COMMENT").next(), Some("mine"));
    assert_eq!(tags.first(Key::Title), Some("Alison"));
    assert_eq!(tags.first(Key::Date), Some("1993"));

    // Without a release, everything is left over.
    let album = &mut import.albums[0];
    album.choose(None);
    let names: Vec<_> = album.leftovers().into_iter().map(|it| it.name).collect();
    assert_eq!(names, ["COMMENT", "BPM", "YEAR"]);
}

#[test]
fn refuses_strange_folders() {
    let setup = Setup::new();
    fs::create_dir_all(setup.folder.path().join("music/inside")).unwrap();
    fs::create_dir(setup.folder.path().join("empty")).unwrap();
    for folder in ["music", "music/inside", ""] {
        let result = setup.read(&[folder]);
        let is_inside = matches!(result, Err(crate::Error::Import(Error::InsideLibrary(_))));
        assert!(is_inside, "{folder}");
    }
    let empty = setup.read(&["empty"]);
    assert!(matches!(empty, Err(crate::Error::Import(Error::NoMusic))));
    let missing = setup.read(&["missing"]);
    assert!(matches!(
        missing,
        Err(crate::Error::Import(Error::Unreadable { .. }))
    ));
    // Nothing gets imported twice.
    let import = setup.read(&["new/Album", "new", "new"]).unwrap();
    assert_eq!(import.albums.len(), 1);
}
