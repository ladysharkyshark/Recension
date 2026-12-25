//! Edits real files in a temporary library, with a pretend internet.

use recension_core::tags::Key;
use recension_match::pick::Verdict;
use recension_testkit::flac::Flac;

use super::*;
use crate::import::tests::{LYRICS, Setup, picture, song as new_song};
use crate::matching::tests::{SONGS, SOUVLAKI_JP, SOUVLAKI_US, client, status};

const FOLDER: &str = "Slowdive/Souvlaki";

/// Everything in a folder, by its path.
type Snapshot = BTreeMap<String, Vec<u8>>;

struct Test {
    setup: Setup,
}

impl Test {
    /// The library has one album, without lyrics, a cover or IDs.
    fn new() -> Self {
        let test = Self {
            setup: Setup::new(),
        };
        for (number, title) in SONGS.iter().enumerate() {
            test.write(&format!("{number}.flac"), new_song(title, 44_100));
        }
        test.scan();
        test
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        self.setup.write(&format!("music/{FOLDER}/{name}"), content);
    }

    fn scan(&self) {
        let scan = self.setup.engine().scan(Options::default());
        scan.finish().unwrap();
    }

    /// Reads all albums again, and looks for what they lack.
    fn open(&self, fixes: &[ProblemKind]) -> Edit {
        let engine = self.setup.engine();
        let library = engine.library().unwrap();
        let albums: Vec<_> = (0..library.albums().len()).collect();
        let edit = engine.open_edit(&library, &albums, BTreeSet::new());
        let mut edit = edit.finish().unwrap().unwrap();
        if fixes.is_empty() {
            return edit;
        }
        // The same again, but with the pretend internet.
        let songs = edit.albums.iter().flat_map(|album| &album.songs);
        let songs = songs.map(|song| song.path.clone()).collect();
        drop(edit);
        let never = AtomicBool::new(false);
        let folders = [PathBuf::new()].into();
        let fixes = fixes.iter().copied().collect();
        let read = engine.read_albums(&songs, folders, &fixes, &|_| (), &never);
        edit = read.unwrap().unwrap();
        let client = client(&self.setup.music_brainz, &never);
        let web = Web {
            transport: &self.setup.servers,
            cancel: &never,
        };
        let preferences = engine.preferences();
        assert!(look_up_all(
            &client,
            &web,
            &mut edit.albums,
            &preferences,
            |_| ()
        ));
        edit
    }

    fn snapshot(&self, folder: &str) -> Snapshot {
        let files = self.setup.files(folder).into_iter();
        files
            .map(|name| {
                let path = self.setup.folder.path().join(folder).join(&name);
                (name, fs::read(path).unwrap())
            })
            .collect()
    }

    fn names(&self) -> Vec<String> {
        let files = self.setup.files("music").into_iter();
        files
            .map(|name| name.replace(&format!("{FOLDER}/"), ""))
            .collect()
    }

    fn tags(&self, name: &str) -> Tags {
        self.setup.new_song(&format!("{FOLDER}/{name}")).1
    }
}

fn run(edit: Edit) -> Done {
    let done = edit.run(&edit.plan()).finish().unwrap();
    assert_eq!(done.summary.failures, []);
    done
}

fn undo(test: &Test, history: &mut History) -> Done {
    let done = test.setup.engine().undo(history.last().unwrap());
    let done = done.finish().unwrap();
    history.undone(&done);
    done
}

fn values(tags: &Tags, name: &str) -> Vec<String> {
    tags.named(name).map(str::to_owned).collect()
}

#[test]
fn changes_nothing_without_a_wish() {
    let test = Test::new();
    let before = test.snapshot("music");
    let edit = test.open(&[]);
    assert!(edit.plan().iter().all(Planned::is_empty));
    assert!(run(edit).undo.is_empty());
    assert_eq!(test.snapshot("music"), before);
}

#[test]
fn edits_tags_and_takes_it_back() {
    let test = Test::new();
    let before = test.snapshot("music");
    let mut edit = test.open(&[]);
    let album = &mut edit.albums[0];
    let genres = ["Shoegaze".to_owned(), "Dream pop".to_owned()];
    album.set_tag(0..3, "genre", &genres).unwrap();
    album.set_tag([1], "Comment", &[]).unwrap();
    album.set_tag([2], "BPM", &["103".to_owned()]).unwrap();
    let plan = edit.plan();
    let [shared] = &plan[0].shared[..] else {
        panic!("{plan:?}")
    };
    assert_eq!(
        (&*shared.name, &shared.after[..]),
        ("GENRE", &genres[..]),
        "{plan:?}"
    );
    assert_eq!(plan[0].songs[0], []);
    assert_eq!(plan[0].songs[1][0].now, ["mine"]);
    assert_eq!(plan[0].songs[1][0].after, [""; 0]);
    let done = run(edit);
    assert_eq!(done.summary.imported, [0]);
    assert_eq!(values(&test.tags("0.flac"), "GENRE"), genres);
    assert_eq!(values(&test.tags("0.flac"), "COMMENT"), ["mine"]);
    assert_eq!(values(&test.tags("1.flac"), "COMMENT"), [""; 0]);
    assert_eq!(test.setup.files("home/Trash/files"), [""; 0]);
    // The index knows it already.
    let library = test.setup.engine().library().unwrap();
    let tags = &library.tracks()[0].track.tags;
    assert_eq!(values(tags, "GENRE"), genres);

    let mut history = History::default();
    history.add(done.undo);
    assert_eq!(undo(&test, &mut history).summary.imported, [0]);
    assert!(history.last().is_none());
    for (name, old) in before {
        let song = |content: &[u8]| recension_tags::read(io::Cursor::new(content)).unwrap();
        let new = fs::read(test.setup.folder.path().join("music").join(name)).unwrap();
        assert_eq!(song(&new).tags, song(&old).tags);
    }
}

#[test]
fn takes_back_several_changes() {
    let test = Test::new();
    let mut history = History::default();
    for (genre, lyrics) in [("one", "[00:01.00]One"), ("two", "[00:02.00]Two")] {
        let mut edit = test.open(&[]);
        let album = &mut edit.albums[0];
        album.set_tag(0..3, "GENRE", &[genre.to_owned()]).unwrap();
        album.lyrics.insert(0, lyrics.to_owned());
        history.add(run(edit).undo);
    }
    let state = || {
        let lyrics = test.snapshot("music").remove("Slowdive/Souvlaki/0.lrc");
        let lyrics = lyrics.map(|text| String::from_utf8(text).unwrap());
        (values(&test.tags("0.flac"), "GENRE"), lyrics)
    };
    assert_eq!(state(), (vec!["two".into()], Some("[00:02.00]Two".into())));
    assert_eq!(undo(&test, &mut history).summary.failures, []);
    assert_eq!(state(), (vec!["one".into()], Some("[00:01.00]One".into())));
    assert_eq!(undo(&test, &mut history).summary.failures, []);
    assert_eq!(state(), (vec![], None));
    assert!(history.last().is_none());
}

#[test]
fn never_takes_back_what_others_did() {
    let test = Test::new();
    let mut edit = test.open(&[]);
    let album = &mut edit.albums[0];
    album.set_tag([0, 1], "GENRE", &["one".to_owned()]).unwrap();
    let undo = run(edit).undo;
    let mut changed = new_song("Alison", 44_100);
    changed.extend(b"changed");
    test.write("1.flac", changed);
    let before = test.snapshot("music");
    let done = test.setup.engine().undo(&undo).finish().unwrap();
    assert_eq!(done.summary.imported, [0; 0]);
    assert_eq!(done.summary.failures.len(), 1);
    assert_eq!(test.snapshot("music"), before);
}

#[test]
fn never_writes_into_an_unmounted_library() {
    let test = Test::new();
    let mut edit = test.open(&[]);
    edit.albums[0].lyrics.insert(0, LYRICS.to_owned());
    let plan = edit.plan();
    // The song isn't written, so nothing else would notice.
    let plan = [Planned {
        retagged: Vec::new(),
        ..plan[0].clone()
    }];
    let music = test.setup.folder.path().join("music");
    fs::rename(&music, music.with_extension("old")).unwrap();
    fs::create_dir(&music).unwrap();
    let done = edit.run(&plan).finish().unwrap();
    assert_eq!(done.summary.failures.len(), 1);
    assert_eq!(fs::read_dir(music).unwrap().count(), 0);
}

#[test]
fn finds_lyrics() {
    let test = Test::new();
    test.write("0.lrc", "[00:00.50]My own");
    test.write("1.txt", "My own");
    test.scan();
    let edit = test.open(&[ProblemKind::Lyrics]);
    // Nobody has asked for anything else.
    assert!(test.setup.music_brainz.requests.lock().unwrap().is_empty());
    assert_eq!(test.setup.servers.requests.borrow().len(), 2);
    run(edit);
    let after = test.snapshot("music");
    let file = |name: &str| str::from_utf8(&after[&format!("{FOLDER}/{name}")]).unwrap();
    assert_eq!(file("0.lrc"), "[00:00.50]My own");
    assert_eq!(file("1.lrc"), LYRICS);
    assert_eq!(file("1.txt"), "My own");
    assert_eq!(file("2.lrc"), LYRICS);
    assert_eq!(test.tags("0.flac").first(Key::Lyrics), None);
    assert_eq!(test.tags("1.flac").first(Key::Lyrics), Some(LYRICS));
    let library = test.setup.engine().library().unwrap();
    assert_eq!(library.count(ProblemKind::Lyrics), 0);
}

#[test]
fn replaces_and_removes_lyrics() {
    let test = Test::new();
    test.write("0.lrc", "[00:00.50]My own");
    test.write("1.lrc", "[00:00.50]My own");
    test.write("1.txt", "My own");
    let mut edit = test.open(&[]);
    let lyrics = &mut edit.albums[0].lyrics;
    lyrics.insert(0, "Without times".to_owned());
    lyrics.insert(1, String::new());
    let done = run(edit);
    let names = ["0.flac", "0.txt", "1.flac", "2.flac"];
    assert_eq!(test.names(), names);
    assert_eq!(test.setup.files("home/Trash/files").len(), 3);
    let tags = test.tags("0.flac");
    assert_eq!(tags.first(Key::Lyrics), Some("Without times"));
    let undone = test.setup.engine().undo(&done.undo).finish().unwrap();
    assert_eq!(undone.summary.failures, []);
    let names = ["0.flac", "0.lrc", "1.flac", "1.lrc", "1.txt", "2.flac"];
    assert_eq!(test.names(), names);
}

#[test]
fn finds_a_cover() {
    let test = Test::new();
    let edit = test.open(&[ProblemKind::Cover]);
    assert_eq!(edit.albums[0].open_question(), None);
    // The songs stay the same.
    assert_eq!(edit.plan()[0].retagged, []);
    run(edit);
    assert_eq!(test.names(), ["0.flac", "1.flac", "2.flac", "cover.png"]);
    let library = test.setup.engine().library().unwrap();
    assert_eq!(library.count(ProblemKind::Cover), 0);
    // It isn't replaced by itself.
    let edit = test.open(&[ProblemKind::Cover]);
    assert!(edit.plan()[0].is_empty());
}

#[test]
fn takes_the_cover_out_of_a_song() {
    let test = Test::new();
    let comments = ["TITLE=Alison", "ALBUM=Souvlaki", "ALBUMARTIST=Slowdive"];
    let song = Flac::default().comments(comments).image(3, &picture());
    test.write("0.flac", song.sound(&[1, 2, 3, 4]).build());
    let edit = test.open(&[ProblemKind::Cover]);
    assert!(test.setup.servers.requests.borrow().is_empty());
    assert!(test.setup.music_brainz.requests.lock().unwrap().is_empty());
    run(edit);
    let cover = test.snapshot("music").remove("Slowdive/Souvlaki/cover.png");
    assert_eq!(cover, Some(picture()));
}

#[test]
fn replaces_a_cover() {
    let test = Test::new();
    test.write("folder.jpg", "old");
    test.setup.write("mine.png", picture());
    let mut edit = test.open(&[]);
    let mine = test.setup.folder.path().join("mine.png");
    edit.albums[0].cover = Some(read_cover(&mine).unwrap());
    let done = run(edit);
    assert_eq!(test.names(), ["0.flac", "1.flac", "2.flac", "cover.png"]);
    assert!(mine.exists());
    test.setup.engine().undo(&done.undo).finish().unwrap();
    assert_eq!(test.names(), ["0.flac", "1.flac", "2.flac", "folder.jpg"]);
    assert!(read_cover(&test.setup.folder.path().join("new/Album/rip.log")).is_err());
}

#[test]
fn writes_the_tags_of_a_release() {
    let test = Test::new();
    test.write("0.lrc", "[00:00.50]My own");
    let mut edit = test.open(&[ProblemKind::MusicBrainz]);
    let album = &mut edit.albums[0];
    assert_eq!(album.open_question(), None);
    album.keep_tag(0..3, "year");
    let year = |plan: &Planned| {
        let year = plan.shared.iter().find(|change| change.name == "YEAR");
        year.cloned()
    };
    let kept = year(&edit.plan()[0]).unwrap();
    assert!(kept.is_typed && kept.now == kept.after);
    edit.albums[0].reset_tag(0..3, "YEAR");
    assert_eq!(year(&edit.plan()[0]).unwrap().after, [""; 0]);
    edit.albums[0].keep_tag(0..3, "YEAR");
    run(edit);
    let tags = test.tags("0.flac");
    assert_eq!(tags.first(Key::AlbumId), Some(SOUVLAKI_US));
    assert_eq!(values(&tags, "YEAR"), ["2001"]);
    assert_eq!(values(&tags, "COMMENT"), ["mine"]);
    // Nobody has asked for lyrics or a cover.
    assert_eq!(tags.first(Key::Lyrics), None);
    assert_eq!(test.names(), ["0.flac", "0.lrc", "1.flac", "2.flac"]);
    assert!(test.setup.servers.requests.borrow().is_empty());
}

#[test]
fn uses_the_release_that_someone_chose() {
    let test = Test::new();
    let engine = test.setup.engine();
    let library = engine.library().unwrap();
    let edit = test.open(&[ProblemKind::MusicBrainz]);
    let candidates = &edit.albums[0].found.matches.candidates;
    let mut candidates = candidates.iter().map(|candidate| &candidate.release);
    let jp = candidates.find(|release| release.id == SOUVLAKI_JP);
    engine
        .keep_release(&library, 0, jp.unwrap().clone())
        .unwrap();
    drop(edit);
    run(test.open(&[ProblemKind::MusicBrainz]));
    assert_eq!(test.tags("0.flac").first(Key::AlbumId), Some(SOUVLAKI_JP));
}

#[test]
fn asks_if_the_release_does_not_fit() {
    let test = Test::new();
    let song = test.setup.folder.path().join("music").join(FOLDER);
    fs::remove_file(song.join("2.flac")).unwrap();
    test.scan();
    let mut edit = test.open(&[ProblemKind::MusicBrainz, ProblemKind::Lyrics]);
    assert_eq!(edit.albums[0].open_question(), Some(Verdict::Confirm));
    // The rest doesn't have to wait for an answer.
    let plan = edit.plan();
    assert_eq!(plan[0].shared, []);
    assert_eq!(plan[0].written.len(), 2);
    edit.albums[0].found.choose(Some(0));
    assert_ne!(edit.plan()[0].shared, []);
    edit.albums[0].found.choose(None);
    assert_eq!(edit.plan()[0].shared, []);
    assert_eq!(edit.albums[0].open_question(), None);
}

#[test]
fn repairs_tags() {
    let test = Test::new();
    let comments = ["TITLE=Alison", "ARTIST=Slowdive", "ALBUM=Souvlaki"];
    let comments = [
        &comments[..],
        &["ALBUMARTIST=Slowdive", "TRACKNUMBER=1", "damaged"],
    ]
    .concat();
    let song = Flac::default().comments(comments).sound(&[1, 2, 3, 4]);
    test.write("0.flac", song.id3("Something else").build());
    test.scan();
    let library = test.setup.engine().library().unwrap();
    assert_eq!(library.count(ProblemKind::Tags), 1);
    // By itself, that's no reason to change anything.
    assert!(test.open(&[]).plan()[0].is_empty());

    let edit = test.open(&[ProblemKind::Tags]);
    assert!(test.setup.music_brainz.requests.lock().unwrap().is_empty());
    let plan = edit.plan();
    assert_eq!(plan[0].retagged.len(), 1);
    assert_eq!(plan[0].notes.len(), 2, "{plan:?}");
    run(edit);
    let library = test.setup.engine().library().unwrap();
    assert_eq!(library.count(ProblemKind::Tags), 0);
    assert_eq!(test.tags("0.flac").first(Key::Title), Some("Alison"));
}

#[test]
fn leaves_links_and_other_formats_alone() {
    let test = Test::new();
    let folder = test.setup.folder.path().join("music").join(FOLDER);
    let elsewhere = test.setup.folder.path().join("elsewhere.flac");
    fs::rename(folder.join("0.flac"), &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, folder.join("0.flac")).unwrap();
    let before = fs::read(&elsewhere).unwrap();
    let mut edit = test.open(&[]);
    let genre = ["one".to_owned()];
    edit.albums[0].set_tag(0..3, "GENRE", &genre).unwrap();
    let plan = edit.plan();
    assert_eq!(plan[0].retagged.len(), 2);
    assert!(plan[0].notes[0].contains("0.flac: it's a link"));
    run(edit);
    assert!(folder.join("0.flac").is_symlink());
    assert_eq!(fs::read(elsewhere).unwrap(), before);
}

#[test]
fn refuses_unusable_names() {
    let test = Test::new();
    let mut edit = test.open(&[]);
    let album = &mut edit.albums[0];
    for name in ["", " ", "A=B", "MÄH", "A\nB"] {
        let result = album.set_tag([0], name, &[]);
        assert!(matches!(result, Err(InvalidName::Unusable(_))), "{name}");
    }
    let result = album.set_tag([0], "lyrics", &[]);
    assert_eq!(result, Err(InvalidName::Lyrics("LYRICS".to_owned())));
}

#[test]
fn works_offline() {
    let mut test = Test::new();
    let web = Arc::get_mut(&mut test.setup.music_brainz).unwrap();
    web.special.push(("", status(400)));
    test.setup.servers.status = 503;
    let before = test.snapshot("music");
    let edit = test.open(&ProblemKind::ALL);
    let plan = edit.plan();
    assert!(plan[0].is_empty());
    assert!(plan[0].notes.len() >= 2, "{plan:?}");
    run(edit);
    assert_eq!(test.snapshot("music"), before);
}

#[test]
fn finds_albums_that_have_moved_on() {
    let test = Test::new();
    let engine = test.setup.engine();
    let library = engine.library().unwrap();
    let music = test.setup.folder.path().join("music");
    fs::rename(music.join(FOLDER), music.join("elsewhere")).unwrap();
    let edit = engine.open_edit(&library, &[0], BTreeSet::new()).finish();
    let gone = matches!(edit, Err(crate::Error::Edit(Error::Unreadable { .. })));
    assert!(gone);
}
