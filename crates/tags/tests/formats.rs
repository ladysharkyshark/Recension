//! Reads a short silent file in each format. `silence/make.py` made them.

use std::io::Cursor;
use std::time::Duration;

use lofty::config::WriteOptions;
use lofty::picture::{Picture, PictureType};
use lofty::tag::{Tag, TagExt, TagType};
use recension_core::tags::{Entry, Key};
use recension_core::track::Codec;
use recension_tags::{Contents, Error, read, read_cover};

fn read_bytes(file: &[u8]) -> Contents {
    read(Cursor::new(file)).unwrap()
}

macro_rules! silence {
    ($name:literal) => {
        read_bytes(include_bytes!(concat!("silence/", $name)))
    };
}

/// All files have the same tags, under whatever names Picard uses.
#[test]
fn understands_picards_tags_in_every_format() {
    for (name, contents) in [
        ("aac.m4a", silence!("aac.m4a")),
        ("alac.m4a", silence!("alac.m4a")),
        ("id3.mp3", silence!("id3.mp3")),
        ("pcm.aiff", silence!("pcm.aiff")),
        ("pcm.wav", silence!("pcm.wav")),
        ("tags.ogg", silence!("tags.ogg")),
        ("tags.opus", silence!("tags.opus")),
        ("tags.wv", silence!("tags.wv")),
    ] {
        let tags = &contents.tags;
        for (key, expected) in [
            (Key::Title, "Jóga"),
            (Key::Artist, "Björk"),
            (Key::Album, "Homogenic"),
            (Key::AlbumArtist, "Björk"),
            (Key::Date, "1997-09-22"),
            (Key::OriginalDate, "1997"),
            (Key::Lyrics, "[00:01.00]La"),
            (Key::RecordingId, "recording"),
            (Key::AlbumId, "album"),
            (Key::TrackId, "track"),
        ] {
            // lofty doesn't know Picard's name for this one in WavPack files.
            if (name, key) != ("tags.wv", Key::OriginalDate) {
                assert_eq!(tags.first(key), Some(expected), "{key:?} in {name}");
            }
        }
        assert_eq!(tags.number(Key::TrackNumber), Some(2), "{name}");
        assert_eq!(tags.number(Key::DiscNumber), Some(1), "{name}");
    }
}

#[test]
fn knows_the_sound_in_every_format() {
    for (contents, codec, sample_rate, bit_depth) in [
        (silence!("aac.m4a"), Codec::Aac, 44_100, None),
        (silence!("alac.m4a"), Codec::Alac, 44_100, Some(16)),
        (silence!("id3.mp3"), Codec::Mp3, 44_100, None),
        (silence!("pcm.aiff"), Codec::Pcm, 44_100, Some(16)),
        (silence!("pcm.wav"), Codec::Pcm, 44_100, Some(16)),
        (silence!("tags.ogg"), Codec::Vorbis, 44_100, None),
        (silence!("tags.opus"), Codec::Opus, 48_000, None),
        (silence!("tags.wv"), Codec::WavPack, 44_100, Some(16)),
    ] {
        let audio = contents.audio;
        assert_eq!(audio.codec, codec);
        assert_eq!(audio.sample_rate, sample_rate, "{codec:?}");
        assert_eq!(audio.bit_depth, bit_depth, "{codec:?}");
        assert_eq!(audio.channels, 2, "{codec:?}");
        // Some encoders add a little silence of their own.
        let range = Duration::from_millis(90)..Duration::from_millis(200);
        assert!(
            range.contains(&audio.duration),
            "{codec:?}: {:?}",
            audio.duration
        );
    }
}

#[test]
fn keeps_unknown_names_where_the_format_shares_ours() {
    for contents in [silence!("tags.ogg"), silence!("tags.opus")] {
        let kept = |entry: &Entry| {
            matches!(entry, Entry::Field { name, value }
                if name.eq_ignore_ascii_case("MY OWN TAG") && value == "kept")
        };
        assert!(contents.tags.entries().iter().any(kept));
    }
}

#[test]
fn refuses_other_files() {
    for file in [&b""[..], b"fLa", b"just some text that is not audio"] {
        let error = read(Cursor::new(file)).unwrap_err();
        assert!(matches!(error, Error::Unsupported(_)), "{error}");
    }
}

#[test]
fn finds_covers() {
    let mut file = Cursor::new(include_bytes!("silence/id3.mp3").to_vec());
    assert_eq!(read_cover(&mut file).unwrap(), None);

    let mut tag = Tag::new(TagType::Id3v2);
    for (kind, image) in [
        (PictureType::CoverBack, "back"),
        (PictureType::CoverFront, "front"),
    ] {
        let picture = Picture::unchecked(image.into()).pic_type(kind).build();
        tag.push_picture(picture);
    }
    file.set_position(0);
    tag.save_to(&mut file, WriteOptions::default()).unwrap();
    file.set_position(0);
    assert_eq!(read_cover(&mut file).unwrap().unwrap(), b"front");

    let error = read_cover(Cursor::new(b"nonsense")).unwrap_err();
    assert!(matches!(error, Error::Unsupported(_)), "{error}");
}
