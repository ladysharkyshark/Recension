//! Reads generated FLAC files, most of them damaged in some way.

use std::io::{Cursor, Read, Seek, SeekFrom};
use std::time::Duration;

use lofty::config::ParseOptions;
use lofty::file::AudioFile;
use lofty::flac::FlacFile;
use proptest::prelude::*;
use recension_core::tags::Entry;
use recension_core::track::Codec;
use recension_tags::flac::Damage;
use recension_tags::{Contents, Error, read, read_cover};
use recension_testkit::flac::{Flac, comment_block};

fn read_file(file: &Flac) -> Contents {
    read(Cursor::new(file.build())).unwrap()
}

fn damage(file: &[u8]) -> Damage {
    match read(Cursor::new(file)) {
        Err(Error::Flac(damage)) => damage,
        other => panic!("expected damage, but got {other:?}"),
    }
}

fn field(name: &str, value: &str) -> Entry {
    Entry::Field {
        name: name.into(),
        value: value.into(),
    }
}

fn malformed(bytes: &[u8]) -> Entry {
    Entry::Malformed(bytes.into())
}

#[test]
fn describes_the_sound() {
    let audio = read_file(&Flac {
        sample_rate: 96_000,
        bit_depth: 24,
        channels: 6,
        samples: 96_000 * 90 + 48_000,
        ..Flac::default()
    })
    .audio;
    assert_eq!(audio.codec, Codec::Flac);
    assert_eq!(audio.sample_rate, 96_000);
    assert_eq!(audio.bit_depth, Some(24));
    assert_eq!(audio.channels, 6);
    assert_eq!(audio.duration, Duration::from_millis(90_500));
    assert_eq!(audio.md5, Some(*b"checksum of song"));
    assert!(!audio.has_picture);
    assert!(!audio.has_stray_id3);
}

#[test]
fn an_empty_checksum_is_not_a_checksum() {
    let file = Flac {
        md5: [0; 16],
        ..Flac::default()
    };
    assert_eq!(read_file(&file).audio.md5, None);
}

#[test]
fn keeps_comments_exactly() {
    let file = Flac::default().comments(["ARTISTS=a", "artists=b", "ARTISTS=a", "T=x=y", "E="]);
    assert_eq!(
        read_file(&file).tags.entries(),
        [
            field("ARTISTS", "a"),
            field("artists", "b"),
            field("ARTISTS", "a"),
            field("T", "x=y"),
            field("E", ""),
        ]
    );
}

/// lofty drops all of the damaged ones without a word.
#[test]
fn keeps_damaged_comments() {
    let damaged: [&[u8]; 4] = [b"ALBUM=\xff\xfe", b"no equals sign", b"K\xc3\xa9Y=v", b"=v"];
    let file =
        Flac::default().comments([&[&b"TITLE=t"[..]], &damaged[..], &[b"DATE=1997"]].concat());
    let tags = read_file(&file).tags;

    let mut expected = vec![field("TITLE", "t")];
    expected.extend(damaged.map(malformed));
    expected.push(field("DATE", "1997"));
    assert_eq!(tags.entries(), expected);
    assert!(tags.has_malformed());
}

/// lofty only keeps the second.
#[test]
fn keeps_both_comment_blocks() {
    let file = Flac::default()
        .comments(["TITLE=first"])
        .comments(["TITLE=second"]);
    assert_eq!(
        read_file(&file).tags.entries(),
        [field("TITLE", "first"), field("TITLE", "second")]
    );
}

#[test]
fn keeps_what_follows_a_wrong_size() {
    let mut block = comment_block(["A=1", "B=2"]);
    let size_of_b = block.len() - 7;
    block[size_of_b] = 200;
    let rest = block[size_of_b..].to_vec();
    assert_eq!(
        read_file(&Flac::default().block(4, block)).tags.entries(),
        [field("A", "1"), malformed(&rest)]
    );
}

#[test]
fn keeps_bytes_after_the_last_comment_unless_they_are_padding() {
    let with = |extra: &[u8]| {
        let block = [comment_block(["A=1"]), extra.to_vec()].concat();
        read_file(&Flac::default().block(4, block)).tags
    };
    assert_eq!(with(&[0; 9]).entries(), [field("A", "1")]);
    assert_eq!(with(b"B=2").entries(), [field("A", "1"), malformed(b"B=2")]);
}

#[test]
fn notices_id3_in_front() {
    let file = Flac::default().id3("wrong").comments(["TITLE=right"]);
    let contents = read_file(&file);
    assert!(contents.audio.has_stray_id3);
    assert_eq!(contents.tags.entries(), [field("TITLE", "right")]);
}

/// Counts how much is read, as an HDD would notice.
struct Counting {
    file: Cursor<Vec<u8>>,
    bytes: usize,
}

impl Read for &mut Counting {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let bytes = self.file.read(buffer)?;
        self.bytes += bytes;
        Ok(bytes)
    }
}

impl Seek for &mut Counting {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(position)
    }
}

#[test]
fn notices_pictures_without_reading_them() {
    let file = Flac::default().picture(5_000_000).comments(["TITLE=t"]);
    let mut file = Counting {
        file: Cursor::new(file.build()),
        bytes: 0,
    };
    let contents = read(&mut file).unwrap();
    assert!(contents.audio.has_picture);
    assert_eq!(contents.tags.entries(), [field("TITLE", "t")]);
    assert!(file.bytes < 20_000, "read {} bytes", file.bytes);
}

#[test]
fn a_file_cut_off_anywhere_in_its_metadata_is_damaged() {
    let whole = Flac::default().comments(["TITLE=t"]).picture(100);
    let whole = Flac {
        audio: Vec::new(),
        ..whole
    }
    .build();
    for length in 4..=whole.len() {
        assert_eq!(
            damage(&whole[..length]),
            Damage::CutOff,
            "after {length} bytes"
        );
    }
}

#[test]
fn refuses_nonsense() {
    let mut other_block_first = Flac::default().build();
    other_block_first[4] = 0x81;
    assert_eq!(damage(&other_block_first), Damage::BadStreamInfo);

    let no_rate = Flac {
        sample_rate: 0,
        ..Flac::default()
    };
    assert_eq!(damage(&no_rate.build()), Damage::BadStreamInfo);

    let forbidden = Flac::default().block(127, vec![1, 2, 3]);
    assert_eq!(damage(&forbidden.build()), Damage::BadBlock);
}

/// Comments that lofty accepts too.
fn any_comment() -> impl Strategy<Value = (String, String)> {
    ("[ -<>-}]{1,12}", "\\PC{0,20}")
}

proptest! {
    #[test]
    fn returns_exactly_what_is_in_the_file(comments in prop::collection::vec(any::<Vec<u8>>(), 0..8)) {
        let tags = read_file(&Flac::default().comments(&comments)).tags;
        let bytes: Vec<Vec<u8>> = tags.entries().iter().map(|entry| match entry {
            Entry::Field { name, value } => format!("{name}={value}").into_bytes(),
            Entry::Malformed(bytes) => bytes.clone(),
        }).collect();
        prop_assert_eq!(bytes, comments);
    }

    #[test]
    fn agrees_with_lofty_on_valid_files(
        comments in prop::collection::vec(any_comment(), 0..8),
        sample_rate in 1_u32..=655_350,
        bit_depth in 4_u8..=32,
        channels in 1_u8..=8,
    ) {
        let texts = comments.iter().map(|(name, value)| format!("{name}={value}"));
        let file = Flac { sample_rate, bit_depth, channels, ..Flac::default() }.comments(texts);
        let ours = read_file(&file);
        let theirs = FlacFile::read_from(&mut Cursor::new(file.build()), ParseOptions::new()).unwrap();

        let tags = theirs.vorbis_comments().unwrap();
        let entries: Vec<_> = tags.items().map(|(name, value)| field(name, value)).collect();
        prop_assert_eq!(ours.tags.entries(), entries);
        let sound = theirs.properties();
        prop_assert_eq!(ours.audio.sample_rate, sound.sample_rate());
        prop_assert_eq!(ours.audio.bit_depth, Some(sound.bit_depth()));
        prop_assert_eq!(ours.audio.channels, sound.channels());
        prop_assert_eq!(ours.audio.md5.unwrap(), sound.signature().to_be_bytes());
    }

    #[test]
    fn never_panics_on_garbage(garbage in any::<Vec<u8>>()) {
        let _ = read(Cursor::new([b"fLaC", &garbage[..]].concat()));
        let _ = read(Cursor::new(garbage));
    }

    #[test]
    fn never_panics_on_damaged_files(
        damage in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..8),
        length in any::<prop::sample::Index>(),
    ) {
        let mut file = Flac::default().id3("t").comments(["A=1", "B=2"]).picture(50).build();
        for (index, byte) in damage {
            let index = index.index(file.len());
            file[index] = byte;
        }
        file.truncate(length.index(file.len()) + 1);
        let _ = read(Cursor::new(file));
    }
}

mod covers {
    use super::*;

    fn cover(file: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        read_cover(Cursor::new(file))
    }

    #[test]
    fn prefers_the_front() {
        let back_only = Flac::default().image(4, b"back");
        assert_eq!(cover(&back_only.build()).unwrap().unwrap(), b"back");
        let both = back_only.image(3, b"front").image(3, b"other");
        assert_eq!(cover(&both.build()).unwrap().unwrap(), b"front");
        assert_eq!(cover(&Flac::default().build()).unwrap(), None);
    }

    #[test]
    fn skips_damaged_pictures() {
        let file = Flac::default()
            .block(6, vec![0, 0, 0, 3, 0xff, 0xff, 0xff, 0xff])
            .image(3, b"front");
        assert_eq!(cover(&file.build()).unwrap().unwrap(), b"front");
    }

    proptest! {
        #[test]
        fn never_panics(cut in 0..200_usize, at in 0..200_usize, byte: u8) {
            let mut file = Flac::default().image(3, &[7; 100]).build();
            file.truncate(200 - cut);
            if let Some(changed) = file.get_mut(at) {
                *changed = byte;
            }
            let _ = cover(&file);
        }
    }
}
