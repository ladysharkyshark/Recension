//! Puts things into an index and gets them out again.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use recension_core::library::Unreadable;
use recension_core::lossy::{Fingerprint, Made, Method, Origin};
use recension_core::tags::{Entry, Tags};
use recension_core::track::{Audio, Codec, Track};
use recension_index::{AlbumKey, Arriving, Content, Index, Pick, Record, Role, Stamp};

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

#[test]
fn remembers_the_lossy_copy() {
    let made = |method, version| Made {
        origin: Origin {
            source: OsStr::from_bytes(b"not \xff text").into(),
            method,
            version: Fingerprint([version; 16]),
            identity: Fingerprint([200; 16]),
        },
        stamp: Stamp {
            size: 1,
            modified: -2,
            changed: 3,
        },
    };
    let song = |version| (PathBuf::from("a.opus"), made(Method::Opus, version));
    let cover = (PathBuf::from("cover.avif"), made(Method::Avif, 1));
    let copy = (PathBuf::from("b.mp3"), made(Method::Copy, 1));

    let mut index = Index::in_memory().unwrap();
    let before = [song(1), cover.clone(), copy.clone()];
    index.announce(&before).unwrap();
    assert!(index.made().unwrap().is_empty());
    assert_eq!(index.pending().unwrap(), before.clone().into());
    index.settle(&before, &[]).unwrap();
    assert_eq!(index.made().unwrap(), before.into());
    assert!(index.pending().unwrap().is_empty());

    // Until it's settled, both are there.
    index.announce(&[song(2)]).unwrap();
    assert_eq!(index.made().unwrap()[Path::new("a.opus")], song(1).1);
    assert_eq!(index.pending().unwrap(), [song(2)].into());
    index.settle(&[song(2)], &[cover.0]).unwrap();
    assert_eq!(index.made().unwrap(), [song(2), copy].into());
    assert!(index.pending().unwrap().is_empty());
}

#[test]
fn never_replaces_a_choice_with_a_guess() {
    let index = Index::in_memory().unwrap();
    let album = AlbumKey {
        folder: OsStr::from_bytes(b"not \xff text").into(),
        title: "homogenic".into(),
        ..AlbumKey::default()
    };
    let other = AlbumKey {
        own_id: "x".into(),
        ..album.clone()
    };
    let pick = |is_chosen, details: &str| Pick {
        is_chosen,
        details: details.into(),
    };
    index.save_pick(&album, &pick(false, "1")).unwrap();
    index.save_pick(&other, &pick(false, "other")).unwrap();
    index.save_pick(&album, &pick(false, "2")).unwrap();
    assert_eq!(index.picks().unwrap()[&album], pick(false, "2"));
    index.save_pick(&album, &pick(true, "3")).unwrap();
    index.save_pick(&album, &pick(false, "4")).unwrap();
    assert_eq!(index.picks().unwrap()[&album], pick(true, "3"));
    index.save_pick(&album, &pick(true, "5")).unwrap();
    assert_eq!(index.picks().unwrap()[&album], pick(true, "5"));

    index.forget_pick(&album).unwrap();
    let left: Vec<_> = index.picks().unwrap().into_iter().collect();
    assert_eq!(left, [(other, pick(false, "other"))]);
}

#[test]
fn remembers_albums_on_their_way() {
    let mut index = Index::in_memory().unwrap();
    let file = |role, path: &str| Arriving {
        role,
        path: path.into(),
        stamp: record("", Content::Other).stamp,
    };
    let files = [
        file(Role::New, "a/1.flac"),
        file(Role::Original, "/downloads/1.wav"),
        file(Role::Old, "a/1.flac"),
    ];
    index.announce_album(1, &files).unwrap();
    index.announce_album(2, &files[..1]).unwrap();
    // Numbers can't be used twice, and nothing gets mixed up.
    assert!(index.announce_album(1, &files).is_err());
    assert_eq!(index.arriving().unwrap()[&1], files);

    index.save(&[record("a/2.flac", Content::Other)]).unwrap();
    let new = record("a/1.flac", Content::Other);
    let gone = [Path::new("a/1.flac"), Path::new("a/2.flac")];
    index.settle_album(1, &[new], &gone).unwrap();
    assert_eq!(index.load().unwrap().other_files, [Path::new("a/1.flac")]);
    assert_eq!(index.arriving().unwrap()[&1], files[1..2]);
    index.forget_album(1).unwrap();
    index.forget_album(2).unwrap();
    assert!(index.arriving().unwrap().is_empty());
}
