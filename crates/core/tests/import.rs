//! Decides where new albums go in small libraries.

use std::path::{Path, PathBuf};
use std::time::Duration;

use recension_core::import::{
    Answers, Content, NewAlbum, NewSong, Note, OnDuplicate, Plan, Present, Problem, Question, plan,
};
use recension_core::library::Library;
use recension_core::names::Naming;
use recension_core::tags::Tags;
use recension_core::track::{Audio, Codec, Track};

const AUDIO: Audio = Audio {
    codec: Codec::Flac,
    sample_rate: 44_100,
    bit_depth: Some(16),
    channels: 2,
    duration: Duration::from_secs(200),
    md5: Some([1; 16]),
    has_picture: false,
    has_stray_id3: false,
};

const SOUVLAKI: &[(&str, &str)] = &[
    ("ALBUM", "Souvlaki"),
    ("ALBUMARTIST", "Slowdive"),
    ("DATE", "2005-11-21"),
    ("ORIGINALDATE", "1993-05-17"),
    ("MEDIA", "CD"),
    ("MUSICBRAINZ_ALBUMARTISTID", "slowdive"),
];

fn tags(fields: &[&[(&str, &str)]]) -> Tags {
    let mut tags = Tags::default();
    for &(name, value) in fields.iter().copied().flatten() {
        tags.push(name, value);
    }
    tags
}

fn song(number: usize, title: &str, album: &[(&str, &str)]) -> NewSong {
    let number = number.to_string();
    NewSong {
        source: format!("{number}.flac").into(),
        audio: AUDIO,
        tags: tags(&[album, &[("TITLE", title), ("TRACKNUMBER", &number)]]),
    }
}

fn souvlaki() -> NewAlbum {
    NewAlbum {
        songs: vec![song(1, "Alison", SOUVLAKI), song(2, "Sing", SOUVLAKI)],
        cover: Some("jpg"),
    }
}

/// A library with these songs and their albums, and other files.
fn library(songs: &[(&str, &[(&str, &str)])], others: &[&str]) -> (Library, Vec<PathBuf>) {
    let tracks = songs.iter().map(|(path, fields)| Track {
        path: path.into(),
        audio: AUDIO,
        tags: tags(&[fields]),
    });
    let others: Vec<_> = others.iter().map(PathBuf::from).collect();
    let files = songs.iter().map(|(path, _)| path.into());
    let files = files.chain(others.iter().cloned()).collect();
    (Library::new(tracks.collect(), others, Vec::new()), files)
}

fn plan_for(album: &NewAlbum, library: &(Library, Vec<PathBuf>), answers: &Answers) -> Plan {
    let present = Present::new(&library.0, library.1.iter().cloned());
    plan(album, &Naming::default(), &present, answers)
}

fn paths(plan: &Plan) -> Vec<&str> {
    let files = plan.files.iter();
    files.map(|file| file.path.to_str().unwrap()).collect()
}

#[test]
fn puts_everything_in_its_place() {
    let mut album = souvlaki();
    album.songs[0].tags.push("LYRICS", "[00:01.00]Listen");
    album.songs[0].audio.sample_rate = 96_000;
    album.songs[1].tags.push("LYRICS", "Sing");
    album.songs[1].source = "2.MP3".into();
    album.songs[1].audio = Audio {
        codec: Codec::Mp3,
        bit_depth: None,
        ..AUDIO
    };
    let plan = plan_for(&album, &library(&[], &[]), &Answers::default());
    assert_eq!(
        paths(&plan),
        [
            "Slowdive/(1993) Souvlaki/01 - Alison.flac",
            "Slowdive/(1993) Souvlaki/01 - Alison.lrc",
            "Slowdive/(1993) Souvlaki/02 - Sing.mp3",
            "Slowdive/(1993) Souvlaki/02 - Sing.txt",
            "Slowdive/(1993) Souvlaki/cover.jpg",
        ]
    );
    let conversion = |file: usize| match plan.files[file].content {
        Content::Song(_, conversion) => conversion,
        _ => unreachable!(),
    };
    assert_eq!(conversion(0).unwrap().sample_rate, 48_000);
    assert_eq!(conversion(2), None);
    assert_eq!(plan.folder, Path::new("Slowdive/(1993) Souvlaki"));
    assert!(plan.questions.is_empty() && plan.problems.is_empty() && plan.notes.is_empty());
}

#[test]
fn keeps_dots_in_titles() {
    let album = NewAlbum {
        songs: vec![song(1, "Mr. Brightside", SOUVLAKI)],
        cover: None,
    };
    let plan = plan_for(&album, &library(&[], &[]), &Answers::default());
    let name = "Slowdive/(1993) Souvlaki/01 - Mr. Brightside.flac";
    assert_eq!(paths(&plan), [name]);
}

#[test]
fn never_takes_a_name_twice() {
    let mut album = souvlaki();
    album.songs[1] = NewSong {
        source: "other.m4a".into(),
        ..song(1, "ALISON", SOUVLAKI)
    };
    album.songs[1].audio.codec = Codec::Aac;
    let plan = plan_for(&album, &library(&[], &[]), &Answers::default());
    let problem = Problem::SameName("1.flac".into(), "other.m4a".into());
    assert_eq!(plan.problems, [problem]);

    let taken = "slowdive/(1993) SOUVLAKI/01 - alison.flac";
    let library = library(&[], &[taken]);
    let plan = plan_for(&souvlaki(), &library, &Answers::default());
    assert_eq!(plan.problems, [Problem::Taken(taken.into())]);
}

#[test]
fn counts_albums_from_the_same_import() {
    let library = library(&[], &[]);
    let mut present = Present::new(&library.0, []);
    let naming = Naming::default();
    let first = plan(&souvlaki(), &naming, &present, &Answers::default());
    present.add(&first);
    let second = plan(&souvlaki(), &naming, &present, &Answers::default());
    assert_eq!(second.problems.len(), 3);
}

#[test]
fn asks_about_albums_it_knows() {
    let old = "Slowdive/(1993) Souvlaki/01 - Alison.flac";
    let library = library(
        &[(old, SOUVLAKI), ("Slowdive/Pygmalion/1.flac", &[])],
        &[
            "Slowdive/(1993) Souvlaki/01 - Alison.lrc",
            "Slowdive/(1993) Souvlaki/cover.png",
            "Slowdive/(1993) Souvlaki/notes.pdf",
        ],
    );
    let answer = |duplicate| Answers {
        duplicate,
        ..Answers::default()
    };

    let plan = plan_for(&souvlaki(), &library, &answer(None));
    assert!(matches!(&plan.questions[..], [Question::Duplicate(albums)] if albums.len() == 1));
    assert!(!plan.questions[0].is_answered(&answer(None)));
    assert_eq!(plan.replaced, [""; 0].map(PathBuf::from));

    let replace = plan_for(&souvlaki(), &library, &answer(Some(OnDuplicate::Replace)));
    assert_eq!(replace.problems, []);
    assert_eq!(
        replace.replaced,
        [
            "Slowdive/(1993) Souvlaki/01 - Alison.flac",
            "Slowdive/(1993) Souvlaki/01 - Alison.lrc",
            "Slowdive/(1993) Souvlaki/cover.png",
        ]
        .map(PathBuf::from)
    );

    let both = plan_for(&souvlaki(), &library, &answer(Some(OnDuplicate::KeepBoth)));
    assert_eq!(both.problems, []);
    assert_eq!(both.replaced, [""; 0].map(PathBuf::from));
    assert_eq!(both.folder, Path::new("Slowdive/(1993) Souvlaki [2005 CD]"));
    assert!(
        both.files
            .iter()
            .all(|file| file.path.starts_with(&both.folder))
    );
}

#[test]
fn knows_albums_by_their_id() {
    let id = [("MUSICBRAINZ_ALBUMID", "ABC")];
    let library = library(&[("x/1.flac", &[("MUSICBRAINZ_ALBUMID", "abc")])], &[]);
    let album = NewAlbum {
        songs: vec![song(1, "Alison", &[SOUVLAKI, &id].concat())],
        cover: None,
    };
    let plan = plan_for(&album, &library, &Answers::default());
    assert_eq!(plan.questions, [Question::Duplicate(vec![0])]);
}

#[test]
fn asks_which_folder_an_artist_gets() {
    let pygmalion = [("ALBUM", "Pygmalion"), ("ALBUMARTIST", "SLOWDIVE")];
    let library = library(&[("SlowDive/Pygmalion/1.flac", &pygmalion)], &[]);
    let plan = plan_for(&souvlaki(), &library, &Answers::default());
    let question = Question::ArtistFolder {
        new: "Slowdive".into(),
        existing: vec!["SlowDive".into()],
    };
    assert_eq!(plan.questions, [question]);

    let answers = Answers {
        artist_folder: Some("SlowDive".into()),
        ..Answers::default()
    };
    assert!(plan.questions[0].is_answered(&answers));
    let plan = plan_for(&souvlaki(), &library, &answers);
    assert_eq!(plan.folder, Path::new("SlowDive/(1993) Souvlaki"));
    assert_eq!(paths(&plan)[0], "SlowDive/(1993) Souvlaki/01 - Alison.flac");
}

#[test]
fn explains_what_it_cannot_do() {
    let mut album = souvlaki();
    album.songs[0].audio.codec = Codec::WavPack;
    album.songs[1].tags = Tags::default();
    let plan = plan_for(&album, &library(&[], &[]), &Answers::default());
    let problems: Vec<_> = plan.problems.iter().map(Problem::to_string).collect();
    assert_eq!(problems.len(), 2);
    assert_eq!(problems[0], "1.flac: WavPack files aren't supported");
    assert!(problems[1].starts_with("2.flac: the name needs $"));
}

#[test]
fn mentions_what_is_unusual() {
    let mut album = souvlaki();
    album.songs[0].audio.sample_rate = 32_000;
    album.songs[1] = song(2, &"la ".repeat(100), SOUVLAKI);
    album.songs[1].audio.md5 = None;
    let plan = plan_for(&album, &library(&[], &[]), &Answers::default());
    assert_eq!(plan.problems, []);
    assert!(matches!(
        &plan.notes[..],
        [
            Note::UnusualRate(_, 32_000),
            Note::Shortened(_),
            Note::NewChecksums(1)
        ]
    ));
    assert_eq!(plan.notes[0].to_string(), "1.flac stays at 32 kHz");
    let checksum = "adds the audio checksum that 1 song lacked";
    assert_eq!(plan.notes[2].to_string(), checksum);
}
