//! Puts things into an index and gets them out again.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use recension_core::library::Unreadable;
use recension_core::tags::{Entry, Tags};
use recension_core::track::{Audio, Codec, Track};
use recension_index::{Content, Index, Record, Stamp};

fn record(path: &str, content: Content) -> Record {
    Record {
        path: path.into(),
        stamp: Stamp {
            size: 1,
            modified: -2,
            changed: 3,
        },
        content,
    }
}

fn song(title: &str) -> (Audio, Tags) {
    let audio = Audio {
        codec: Codec::Flac,
        sample_rate: 44_100,
        bit_depth: Some(16),
        channels: 2,
        duration: Duration::new(200, 123_456_789),
        md5: Some([200; 16]),
        has_picture: true,
        has_stray_id3: false,
    };
    let field = |name: &str, value: &str| Entry::Field {
        name: name.into(),
        value: value.into(),
    };
    let entries = [
        field("title", title),
        field("ARTIST", "b"),
        Entry::Malformed(b"\xff\0".into()),
        field("ARTIST", "a\0"),
        field("EMPTY", ""),
    ];
    (audio, entries.into_iter().collect())
}

#[test]
fn returns_everything_unchanged() {
    let mut index = Index::in_memory().unwrap();
    assert!(index.is_empty().unwrap());

    let not_text = Path::new(OsStr::from_bytes(b"\xff\xfe.jpg"));
    let (audio, tags) = song("1");
    let (other_audio, other_tags) = song("2");
    let mut image = record("", Content::Other);
    image.path = not_text.into();
    index
        .save(&[
            record(
                "2.flac",
                Content::Audio(other_audio.clone(), other_tags.clone()),
            ),
            record("broken.flac", Content::Unreadable("cut off".into())),
            image,
            record("1.flac", Content::Audio(audio.clone(), tags.clone())),
        ])
        .unwrap();

    let everything = index.load().unwrap();
    let track = |path: &str, audio, tags| Track {
        path: path.into(),
        audio,
        tags,
    };
    assert_eq!(
        everything.tracks,
        [
            track("2.flac", other_audio, other_tags),
            track("1.flac", audio, tags)
        ]
    );
    assert_eq!(
        everything.unreadable,
        [Unreadable {
            path: "broken.flac".into(),
            error: "cut off".into()
        }]
    );
    assert_eq!(everything.other_files, [not_text]);
    assert_eq!(index.stamps().unwrap().len(), 4);
    assert!(!index.is_empty().unwrap());
}

#[test]
fn saving_replaces_and_forgetting_removes() {
    let mut index = Index::in_memory().unwrap();
    let (audio, tags) = song("old");
    index
        .save(&[
            record("a.flac", Content::Audio(audio.clone(), tags)),
            record("b.txt", Content::Other),
        ])
        .unwrap();

    let new_tags = Tags::default();
    index
        .save(&[record("a.flac", Content::Audio(audio, new_tags.clone()))])
        .unwrap();
    let everything = index.load().unwrap();
    assert_eq!(everything.tracks.len(), 1);
    assert_eq!(everything.tracks[0].tags, new_tags);

    index
        .forget([Path::new("a.flac"), Path::new("missing")])
        .unwrap();
    let everything = index.load().unwrap();
    assert!(everything.tracks.is_empty());
    assert_eq!(everything.other_files, [Path::new("b.txt")]);
}
