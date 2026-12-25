//! Changing tags must not lose anything, and must not touch the sound.

use std::io::Cursor;
use std::ops::Range;

use proptest::prelude::*;
use recension_core::tags::{Entry, Key, Tags};
use recension_tags::{Error, move_tags, read, read_cover, retag, stray_tags};
use recension_testkit::flac::{Flac, comment_block};

const MP3: &[u8] = include_bytes!("silence/id3.mp3");
const M4A: &[u8] = include_bytes!("silence/aac.m4a");
const ALAC: &[u8] = include_bytes!("silence/alac.m4a");
const VORBIS: &[u8] = include_bytes!("silence/tags.ogg");
const OPUS: &[u8] = include_bytes!("silence/tags.opus");

fn tags_of(file: &[u8]) -> Tags {
    read(Cursor::new(file)).unwrap().tags
}

fn cover_of(file: &[u8]) -> Option<Vec<u8>> {
    read_cover(Cursor::new(file)).unwrap()
}

fn all<'a>(tags: &'a Tags, name: &str) -> Vec<&'a str> {
    tags.named(name).collect()
}

/// What MusicBrainz and the lyrics would add to a song.
fn release() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        ("TITLE", vec!["Jóga = 1"]),
        ("ARTIST", vec!["Björk feat. Nobody"]),
        ("ARTISTS", vec!["Björk", "Nobody"]),
        ("ARTISTSORT", vec!["Björk feat. Nobody"]),
        ("ALBUM", vec!["Homogenic"]),
        ("ALBUMARTIST", vec!["Björk"]),
        ("ALBUMARTISTS", vec!["Björk"]),
        ("ALBUMARTISTSORT", vec!["Björk"]),
        ("TRACKNUMBER", vec!["3"]),
        ("TRACKTOTAL", vec!["10"]),
        ("TOTALTRACKS", vec!["10"]),
        ("DISCNUMBER", vec!["2"]),
        ("DISCTOTAL", vec!["2"]),
        ("DISCSUBTITLE", vec!["More"]),
        ("DATE", vec!["1997-09"]),
        ("ORIGINALDATE", vec!["1997-09-22"]),
        ("ORIGINALYEAR", vec!["1997"]),
        ("COMPILATION", vec!["1"]),
        ("GENRE", vec!["Rock", "Trip Hop"]),
        ("COMPOSER", vec!["Björk", "Sjón"]),
        ("COMPOSERSORT", vec!["Björk", "Sjón"]),
        ("LYRICIST", vec!["Sjón"]),
        ("WRITER", vec!["Björk"]),
        ("CONDUCTOR", vec!["Eumir Deodato"]),
        ("PRODUCER", vec!["Björk", "Mark Bell"]),
        ("ENGINEER", vec!["Markus Dravs"]),
        ("MIXER", vec!["Mark \"Spike\" Stent"]),
        ("DJMIXER", vec!["Nobody"]),
        ("ARRANGER", vec!["Eumir Deodato"]),
        ("REMIXER", vec!["Nobody"]),
        ("DIRECTOR", vec!["Michel Gondry"]),
        (
            "PERFORMER",
            vec![
                "Björk (lead vocals)",
                "Nobody",
                "Octet (Reykjavík) (strings)",
            ],
        ),
        ("WORK", vec!["Jóga"]),
        ("MUSICBRAINZ_WORKID", vec!["work"]),
        ("LANGUAGE", vec!["eng", "isl"]),
        (
            "LICENSE",
            vec!["https://example.com/a", "https://example.com/b"],
        ),
        ("MEDIA", vec!["CD"]),
        ("LABEL", vec!["One Little Indian", "Mother"]),
        ("CATALOGNUMBER", vec!["TPLP71CD", "539 166-2"]),
        ("BARCODE", vec!["731453916623"]),
        ("ASIN", vec!["B000002HQ1"]),
        ("ISRC", vec!["GBAAA9700001", "GBAAA9700002"]),
        ("ITUNESADVISORY", vec!["2"]),
        ("RELEASECOUNTRY", vec!["GB"]),
        ("RELEASESTATUS", vec!["official"]),
        ("RELEASETYPE", vec!["album", "live"]),
        ("SCRIPT", vec!["Latn"]),
        ("LYRICS", vec!["[00:01.00]Emotional\n[00:02.00]landscapes"]),
        (
            "MUSICBRAINZ_ALBUMID",
            vec!["d1a58f2f-7ff0-4d0c-8a4b-0c1b1c5d0b9e"],
        ),
        ("MUSICBRAINZ_ALBUMARTISTID", vec!["a", "b"]),
        ("MUSICBRAINZ_ARTISTID", vec!["a", "b"]),
        ("MUSICBRAINZ_RELEASEGROUPID", vec!["group"]),
        ("MUSICBRAINZ_TRACKID", vec!["new recording"]),
        ("MUSICBRAINZ_RELEASETRACKID", vec!["new track"]),
    ]
}

#[test]
fn stores_a_whole_release_in_every_format() {
    let flac = Flac::default().comments(["TITLE=old"]).build();
    for (format, file) in [
        ("FLAC", &flac[..]),
        ("MP3", MP3),
        ("AAC", M4A),
        ("ALAC", ALAC),
        ("Vorbis", VORBIS),
        ("Opus", OPUS),
    ] {
        let mut tags = tags_of(file);
        tags.set("COMMENT", ["mine"]);
        let file = retag(file, &tags).unwrap();
        for (name, values) in release() {
            tags.set(name, values);
        }
        let new = retag(&file, &tags).unwrap_or_else(|error| panic!("{format}: {error}"));

        let after = tags_of(&new);
        for (name, values) in release() {
            assert_eq!(all(&after, name), values, "{name} in {format}");
        }
        assert_eq!(all(&after, "COMMENT"), ["mine"], "{format}");
        assert_eq!(after.first(Key::Barcode), Some("731453916623"), "{format}");
        assert_eq!(sound(&new), sound(&file), "{format}");
        // Doing it again changes nothing.
        assert_eq!(retag(&new, &tags).unwrap(), new, "{format}");
    }
}

#[test]
fn removes_tags() {
    for file in [MP3, M4A, ALAC, VORBIS, OPUS] {
        let mut tags = tags_of(file);
        for name in ["ALBUM", "LYRICS", "TRACKNUMBER"] {
            tags.set(name, [""; 0]);
        }
        let after = tags_of(&retag(file, &tags).unwrap());
        assert_eq!(after.first(Key::Album), None);
        assert_eq!(after.first(Key::Lyrics), None);
        assert_eq!(after.first(Key::TrackNumber), None);
        assert_eq!(after.first(Key::Title), Some("Jóga"));
    }
}

/// The part of a file that you can hear.
fn sound(file: &[u8]) -> Vec<Vec<u8>> {
    match file {
        [b'f', b'L', b'a', b'C', ..] => vec![file[flac_blocks(file).1..].to_vec()],
        [b'I', b'D', b'3', ..] => vec![file[id3_size(file)..].to_vec()],
        [b'O', b'g', b'g', b'S', ..] => {
            let packets = ogg_packets(file);
            let headers = if file[28..].starts_with(b"\x01vorbis") {
                3
            } else {
                2
            };
            let mut packets: Vec<_> = packets.into_iter().map(|(packet, _)| packet).collect();
            packets.drain(1..headers);
            packets
        }
        _ => mp4_sound(file),
    }
}

fn flac_blocks(file: &[u8]) -> (Vec<(u8, Vec<u8>)>, usize) {
    let mut at = 4;
    let mut blocks = Vec::new();
    loop {
        let size = u32::from_be_bytes([0, file[at + 1], file[at + 2], file[at + 3]]) as usize;
        let kind = file[at];
        blocks.push((kind & 0x7f, file[at + 4..at + 4 + size].to_vec()));
        at += 4 + size;
        if kind & 0x80 != 0 {
            return (blocks, at);
        }
    }
}

mod flac {
    use super::*;

    #[test]
    fn keeps_everything_else() {
        let song = Flac::default()
            .block(3, b"seek points".to_vec())
            .comments([
                &b"TITLE=old"[..],
                b"not a field",
                b"BAD=\xff",
                b"OTHER=kept",
            ])
            .block(1, vec![0; 100])
            .image(4, b"back")
            .image(3, b"front")
            .block(2, b"some application".to_vec())
            .sound(&[5; 20_000])
            .build();
        let mut tags = tags_of(&song);
        tags.set("TITLE", ["new"]);
        let new = retag(&song, &tags).unwrap();

        assert_eq!(tags_of(&new), tags);
        assert!(tags.has_malformed());
        let others = |file: &[u8]| -> Vec<_> {
            let blocks = flac_blocks(file).0.into_iter();
            blocks.filter(|(kind, _)| ![1, 4].contains(kind)).collect()
        };
        assert_eq!(others(&new), others(&song));
        assert_eq!(sound(&new), sound(&song));
        assert_eq!(cover_of(&new).unwrap(), b"front");
        let comments = &flac_blocks(&new).0[1].1;
        assert!(comments.starts_with(b"\x07\0\0\0testkit"), "the encoder");
    }

    #[test]
    fn joins_several_blocks_of_comments() {
        let song = Flac::default().comments(["A=1"]).comments(["B=2"]).build();
        let tags = tags_of(&song);
        let new = retag(&song, &tags).unwrap();
        assert_eq!(tags_of(&new), tags);
        let count = |file| flac_blocks(file).0.iter().filter(|b| b.0 == 4).count();
        assert_eq!((count(&song), count(&new)), (2, 1));
    }

    #[test]
    fn works_without_comments() {
        let mut tags = Tags::default();
        tags.push("TITLE", "new");
        let new = retag(&Flac::default().build(), &tags).unwrap();
        assert_eq!(tags_of(&new), tags);
    }

    #[test]
    fn moves_what_only_id3_has() {
        let mut song = Flac::default()
            .comments(["title=right"])
            .image(3, b"already there");
        song.prefix = id3(&[
            (b"TIT2", b"\x03wrong"),
            (b"TPE1", b"\x03Bj\xc3\xb6rk"),
            (b"TXXX", b"\x03Mine\0kept"),
            (b"APIC", b"\x03image/png\0\x03\0already there"),
            (b"APIC", b"\x03image/png\0\x04\0only here"),
        ]);
        let mut old = [0; 128];
        old[..6].copy_from_slice(b"TAGold");
        old[63..68].copy_from_slice(b"Album");
        old[126] = 7;
        old[127] = 17;
        song.audio.extend(old);
        let song = song.build();

        let stray = stray_tags(&song).unwrap();
        let mut expected = Tags::default();
        for (name, value) in [
            ("ARTIST", "Björk"),
            ("Mine", "kept"),
            ("ALBUM", "Album"),
            ("TRACKNUMBER", "7"),
            ("GENRE", "Rock"),
        ] {
            expected.push(name, value);
        }
        assert_eq!(stray, expected);

        let new = retag(&song, &stray).unwrap();
        assert!(new.starts_with(b"fLaC"));
        assert_eq!(sound(&new), [b"\xff\xf8"]);
        let pictures = flac_blocks(&new).0;
        let pictures = pictures.iter().filter(|(kind, _)| *kind == 6);
        let pictures: Vec<_> = pictures.map(|(_, block)| block).collect();
        assert_eq!(pictures.len(), 2);
        assert!(pictures[0].ends_with(b"already there"));
        assert!(pictures[1].starts_with(&4_u32.to_be_bytes()));
        assert!(pictures[1].ends_with(b"only here"));
    }

    #[test]
    fn refuses_a_damaged_id3_tag() {
        let prefix = id3(&[(b"TPE1", b"\x03a"), (b"TPE1", b"\x03b")]);
        let song = Flac {
            prefix,
            ..Flac::default()
        };
        let song = song.build();
        assert!(stray_tags(&song).is_err());
        assert!(retag(&song, &Tags::default()).is_err());
    }

    /// Compressed sound can have any bytes, even these.
    #[test]
    fn keeps_sound_that_looks_like_a_tag() {
        let mut audio = vec![0x9c; 500];
        audio[372..375].copy_from_slice(b"TAG");
        let song = Flac {
            audio,
            ..Flac::default()
        };
        let song = song.build();
        let new = retag(&song, &Tags::default()).unwrap();
        assert_eq!(sound(&new), sound(&song));
        assert_eq!(stray_tags(&song).unwrap(), Tags::default());
    }

    #[test]
    fn refuses_what_doesnt_fit() {
        let mut tags = Tags::default();
        tags.push("LYRICS", "a".repeat(1 << 24));
        assert!(retag(&Flac::default().build(), &tags).is_err());

        for name in ["", "WITH=SIGN", "ÜMLAUT"] {
            let mut tags = Tags::default();
            tags.push(name, "value");
            let result = retag(&Flac::default().build(), &tags);
            assert!(matches!(result, Err(Error::Lost(_))), "{name}");
        }
    }

    proptest! {
        #[test]
        fn never_loses_a_comment(comments in prop::collection::vec(any::<Vec<u8>>(), 0..8)) {
            let song = Flac::default().comments(&comments).build();
            let new = retag(&song, &tags_of(&song)).unwrap();
            let block = flac_blocks(&new).0.into_iter().find(|(kind, _)| *kind == 4);
            prop_assert_eq!(block.unwrap().1, comment_block(&comments));
        }
    }
}

/// An ID3v2.4 tag with these frames.
fn id3(frames: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let frames: Vec<u8> = frames
        .iter()
        .flat_map(|(id, content)| [*id, &synchsafe(content.len())[..], &[0, 0], content].concat())
        .collect();
    [b"ID3\x04\0\0", &synchsafe(frames.len())[..], &frames].concat()
}

fn synchsafe(size: usize) -> [u8; 4] {
    [21, 14, 7, 0].map(|shift| (size >> shift & 0x7f) as u8)
}

fn id3_size(file: &[u8]) -> usize {
    let size = file[6..10].iter();
    10 + size.fold(0, |size, &byte| size << 7 | usize::from(byte))
}

mod mp3 {
    use super::*;

    fn song(tag: &[u8]) -> Vec<u8> {
        [tag, &MP3[id3_size(MP3)..]].concat()
    }

    #[test]
    fn keeps_frames_it_doesnt_know() {
        let frames: &[(&[u8; 4], &[u8])] = &[
            (b"TIT2", b"\x03old"),
            (b"PRIV", b"me\0\x01\x02"),
            (b"TXXX", b"\x03My Own Tag\0kept"),
            (b"COMM", b"\x03engiTunNORM\0 0000"),
            (b"COMM", b"\x03eng\0a comment"),
            (b"TIPL", b"\x03producer\0A\0tea boy\0B\0"),
            (b"TMCL", b"\x03guitar\0A\0"),
            (b"APIC", b"\x03image/png\0\x03\0front"),
            (b"APIC", b"\x03image/png\0\x04\0back"),
            (b"POPM", b"me\0\xff\0\0\0\x05"),
            (b"TOFN", b"\x03file.mp3"),
            (b"GEOB", b"\0text/plain\0a\0b\0c"),
        ];
        let file = song(&id3(frames));
        let mut tags = tags_of(&file);
        assert_eq!(all(&tags, "COMMENT"), ["a comment"]);
        assert_eq!(all(&tags, "My Own Tag"), ["kept"]);
        assert_eq!(all(&tags, "PRODUCER"), ["A"]);
        assert_eq!(all(&tags, "PERFORMER"), ["B (tea boy)", "A (guitar)"]);
        tags.set("TITLE", ["new"]);
        tags.set("PRODUCER", ["C"]);
        let new = retag(&file, &tags).unwrap();

        for (id, content) in frames {
            let is_there = new.windows(content.len()).any(|part| part == *content);
            let is_changed = matches!(*id, b"TIT2" | b"TIPL" | b"TMCL");
            assert_eq!(is_there, !is_changed, "{}", id.escape_ascii());
        }
        // Other programs look for them in here. The older ID3v2.3 has musicians in the
        // first one too.
        for credits in [&b"\x03producer\0C\0"[..], b"\x03tea boy\0B\0guitar\0A\0"] {
            assert!(new.windows(credits.len()).any(|part| part == credits));
        }
        assert_eq!(all(&tags_of(&new), "PRODUCER"), ["C"]);
        assert_eq!(cover_of(&new).unwrap(), b"front");
        assert_eq!(sound(&new), sound(&file));
    }

    /// lofty would only keep the last one.
    #[test]
    fn separates_musicians_from_what_they_play() {
        for (value, role, name) in [
            ("Rob (drums (drum set))", "drums (drum set)", "Rob"),
            ("Rob (US) (drums)", "drums", "Rob (US)"),
            (
                "Rob (US) (drums (drum set))",
                "drums (drum set)",
                "Rob (US)",
            ),
            ("Rob b)", "", "Rob b)"),
            ("Rob", "", "Rob"),
        ] {
            let mut tags = Tags::default();
            tags.push("PERFORMER", value);
            let new = retag(&song(b""), &tags).unwrap();
            assert_eq!(all(&tags_of(&new), "PERFORMER"), [value]);
            let frame = [role, "\0", name].concat();
            let has_frame = new.windows(frame.len()).any(|it| it == frame.as_bytes());
            assert!(has_frame, "{value}");
        }
    }

    #[test]
    fn refuses_repeated_frames() {
        for frames in [
            [(b"TPE1", &b"\x03a"[..]), (b"TPE1", b"\x03b")],
            [(b"TXXX", b"\x03X\0a"), (b"TXXX", b"\x03X\0b")],
        ] {
            let mut tags = Tags::default();
            tags.push("TITLE", "new");
            let error = retag(&song(&id3(&frames)), &tags).unwrap_err();
            assert!(matches!(error, Error::Unsupported(_)), "{error}");
        }
    }

    #[test]
    fn understands_older_versions() {
        let frame = |id: &[u8], text: &[u8]| {
            let size = (text.len() as u32 + 1).to_be_bytes();
            if id.len() == 3 {
                [id, &size[1..], b"\0", text].concat()
            } else {
                [id, &size[..], b"\0\0\0", text].concat()
            }
        };
        let tag = |version, frames: &[Vec<u8>]| {
            let frames = frames.concat();
            let header = [b'I', b'D', b'3', version, 0, 0];
            [&header[..], &synchsafe(frames.len()), &frames].concat()
        };
        let third = tag(
            3,
            &[
                frame(b"TIT2", b"T"),
                frame(b"TYER", b"1997"),
                frame(b"TDAT", b"2209"),
            ],
        );
        let second = tag(2, &[frame(b"TT2", b"T"), frame(b"TYE", b"1997")]);
        for (file, date) in [(third, "1997-09-22"), (second, "1997")] {
            let file = song(&file);
            let mut tags = tags_of(&file);
            assert_eq!(all(&tags, "DATE"), [date]);
            tags.set("ALBUM", ["new"]);
            let after = tags_of(&retag(&file, &tags).unwrap());
            assert_eq!(all(&after, "TITLE"), ["T"]);
            assert_eq!(all(&after, "DATE"), [date]);
        }
    }

    #[test]
    fn leaves_the_old_kind_of_tag_alone() {
        let mut old = [0; 128];
        old[..6].copy_from_slice(b"TAGold");
        let file = [MP3, &old].concat();
        let mut tags = tags_of(&file);
        tags.set("TITLE", ["new"]);
        let new = retag(&file, &tags).unwrap();
        assert!(new.ends_with(&old));
        assert_eq!(all(&tags_of(&new), "TITLE"), ["new"]);
    }

    /// The old kind of tag has a place for each of these, and nothing says it's there.
    fn old_tag() -> [u8; 128] {
        let mut old = [0; 128];
        old[..6].copy_from_slice(b"TAGold");
        old[33..36].copy_from_slice(b"who");
        old[93..97].copy_from_slice(b"2017");
        old[97..101].copy_from_slice(b"nice");
        old[126] = 7;
        old[127] = 17; // Rock
        old
    }

    #[test]
    fn knows_the_year_in_the_old_kind_of_tag() {
        let only_old = tags_of(&[song(b""), old_tag().to_vec()].concat());
        assert_eq!(all(&only_old, "DATE"), ["2017"]);

        let start = song(&id3(&[(b"TDRC", b"\x032017-05-19")]));
        let file = [&start[..], &old_tag()].concat();
        let mut tags = tags_of(&file);
        assert_eq!(all(&tags, "DATE"), ["2017-05-19"]);
        assert_eq!(all(&tags, "YEAR"), [""; 0]);
        tags.set("ALBUM", ["new"]);
        let after = tags_of(&retag(&file, &tags).unwrap());
        assert_eq!(all(&after, "DATE"), ["2017-05-19"]);
        assert_eq!(all(&after, "ALBUM"), ["new"]);
    }

    #[test]
    fn removes_tags_from_the_old_kind_too() {
        let sound = song(b"");
        let file = [&sound[..], &old_tag()].concat();
        let everything = tags_of(&file);
        for name in ["TITLE", "ARTIST", "DATE", "COMMENT", "TRACKNUMBER", "GENRE"] {
            let mut tags = everything.clone();
            assert_eq!(all(&tags, name).len(), 1, "{name}");
            tags.set(name, [""; 0]);
            let new = retag(&file, &tags).unwrap();
            assert_eq!(tags_of(&new), tags, "{name}");
            assert!(new[..new.len() - 128].ends_with(&sound), "{name}");
        }
    }

    #[test]
    fn adds_a_tag_if_there_is_none() {
        let file = song(b"");
        let mut tags = Tags::default();
        tags.push("TITLE", "new");
        let new = retag(&file, &tags).unwrap();
        assert_eq!(tags_of(&new), tags);
        assert!(new.ends_with(&file));
    }
}

/// The packets in an Ogg file and the positions they end at, with checked checksums.
fn ogg_packets(file: &[u8]) -> Vec<(Vec<u8>, u64)> {
    let mut packets = Vec::new();
    let mut packet = Vec::new();
    let mut rest = file;
    let mut number = 0_u32;
    while !rest.is_empty() {
        let count = usize::from(rest[26]);
        let sizes = &rest[27..27 + count];
        let end = 27 + count + sizes.iter().map(|&size| usize::from(size)).sum::<usize>();
        let mut page = rest[..end].to_vec();
        page[22..26].fill(0);
        assert_eq!(rest[22..26], ogg_pager::crc32(&page).to_le_bytes());
        assert_eq!(rest[18..22], number.to_le_bytes(), "pages are in order");
        assert_eq!(page[5] & 1 != 0, !packet.is_empty(), "a continued packet");
        number += 1;
        let position = u64::from_le_bytes(page[6..14].try_into().unwrap());
        let mut at = 27 + count;
        for &size in sizes {
            packet.extend(&page[at..at + usize::from(size)]);
            at += usize::from(size);
            if size < 255 {
                packets.push((std::mem::take(&mut packet), position));
            }
        }
        rest = &rest[end..];
    }
    packets
}

mod ogg {
    use super::*;

    #[test]
    fn keeps_the_sound_whatever_the_size() {
        for (file, headers) in [(OPUS, 2), (VORBIS, 3)] {
            let before = ogg_packets(file);
            // The largest of these fill several pages. A page has up to 255 × 255 bytes,
            // or 32 × 255 with this library, and hitting that exactly is a special case.
            let mut sizes = vec![0, 1, 100_000];
            sizes.extend(8160 - 400..8160);
            for size in sizes {
                let mut tags = tags_of(file);
                tags.set("LYRICS", ["a".repeat(size)]);
                let new = retag(file, &tags).unwrap();
                let after = ogg_packets(&new);
                assert_eq!(after[0], before[0]);
                assert_eq!(after[2..headers], before[2..headers]);
                assert_eq!(after[headers..], before[headers..], "{size}");
                assert_eq!(tags_of(&new), tags);
            }
        }
    }

    /// Replaces the comments with exactly this packet, on one page.
    fn with_comments(packet: &[u8]) -> Vec<u8> {
        let page_end = |start: usize| {
            let count = usize::from(OPUS[start + 26]);
            let sizes = &OPUS[start + 27..start + 27 + count];
            start + 27 + count + sizes.iter().map(|&s| usize::from(s)).sum::<usize>()
        };
        let first = page_end(0);
        let second = page_end(first);
        let mut page = OPUS[first..first + 26].to_vec();
        page.push((packet.len() / 255 + 1) as u8);
        page.extend(vec![255; packet.len() / 255]);
        page.push((packet.len() % 255) as u8);
        page.extend(packet);
        page[22..26].fill(0);
        let checksum = ogg_pager::crc32(&page).to_le_bytes();
        page[22..26].copy_from_slice(&checksum);
        [&OPUS[..first], &page, &OPUS[second..]].concat()
    }

    #[test]
    fn keeps_damaged_comments_and_other_data() {
        let comments = comment_block([&b"TITLE=old"[..], b"no equals sign", b"BAD=\xff"]);
        // Opus allows more data after the comments, if it starts with an odd number.
        let packet = [b"OpusTags", &comments[..], b"\x01more"].concat();
        let file = with_comments(&packet);
        let mut tags = tags_of(&file);
        assert!(tags.has_malformed());
        tags.set("TITLE", ["new"]);
        let new = retag(&file, &tags).unwrap();
        assert_eq!(tags_of(&new), tags);
        let packet = &ogg_packets(&new)[1].0;
        assert!(packet.starts_with(b"OpusTags\x07\0\0\0testkit"));
        assert!(packet.ends_with(b"\x01more"));
    }

    #[test]
    fn keeps_pictures() {
        // A front cover with the content `front`, as the format wants it.
        let block = [
            &3_u32.to_be_bytes()[..],
            &[0; 24],
            &5_u32.to_be_bytes(),
            b"front",
        ]
        .concat();
        assert_eq!(block.len(), 37);
        let text = b"METADATA_BLOCK_PICTURE=AAAAAwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAVmcm9udA==";
        let comments = comment_block([&b"TITLE=old"[..], text]);
        let file = with_comments(&[b"OpusTags", &comments[..]].concat());
        assert!(read(Cursor::new(&file)).unwrap().audio.has_picture);
        let mut tags = tags_of(&file);
        assert_eq!(tags.entries().len(), 1);
        tags.set("TITLE", ["new"]);
        let new = retag(&file, &tags).unwrap();
        let packet = &ogg_packets(&new)[1].0;
        assert!(packet.windows(text.len()).any(|part| part == text));
    }

    #[test]
    fn refuses_damaged_sound() {
        let mut file = OPUS.to_vec();
        *file.last_mut().unwrap() ^= 1;
        assert!(retag(&file, &tags_of(OPUS)).is_err());
        assert!(retag(&OPUS[..OPUS.len() - 1], &tags_of(OPUS)).is_err());
    }
}

/// Finds the content of the first atom at this path.
fn atom(file: &[u8], path: &str) -> Option<Range<usize>> {
    let mut range = 0..file.len();
    for name in path.split('/') {
        let mut at = range.start;
        range = loop {
            if at >= range.end {
                return None;
            }
            let size = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
            if &file[at + 4..at + 8] == name.as_bytes() {
                break at + 8..at + size;
            }
            at += size;
        };
    }
    Some(range)
}

/// The start of every piece of sound, which has to be where the table says.
fn mp4_sound(file: &[u8]) -> Vec<Vec<u8>> {
    let table = atom(file, "moov/trak/mdia/minf/stbl/stco").unwrap();
    let offsets = file[table][8..].as_chunks().0.iter();
    let offsets = offsets.map(|offset| u32::from_be_bytes(*offset) as usize);
    let mdat = atom(file, "mdat").unwrap();
    offsets
        .map(|offset| {
            assert!(mdat.contains(&offset));
            file[offset..mdat.end].to_vec()
        })
        .collect()
}

mod mp4 {
    use super::*;

    /// Puts the tags in front of the sound, as files for streaming have it.
    fn for_streaming(file: &[u8]) -> Vec<u8> {
        let moov = atom(file, "moov").unwrap();
        let mdat = atom(file, "mdat").unwrap();
        assert!(mdat.end <= moov.start, "the test file has them last");
        let moov = moov.start - 8..moov.end;
        let mdat_start = mdat.start - 8;
        let mut new = [
            &file[..mdat_start],
            &file[moov.clone()],
            &file[mdat_start..moov.start],
        ]
        .concat();
        let table = atom(&new, "moov/trak/mdia/minf/stbl/stco").unwrap();
        for offset in new[table][8..].as_chunks_mut().0 {
            let moved = u32::from_be_bytes(*offset) + moov.len() as u32;
            *offset = moved.to_be_bytes();
        }
        new
    }

    #[test]
    fn keeps_the_sound_where_the_table_says() {
        for file in [M4A, ALAC] {
            let streaming = for_streaming(file);
            assert_eq!(mp4_sound(&streaming), mp4_sound(file));
            for file in [file, &streaming] {
                for size in [0, 10, 5000, 100_000] {
                    let mut tags = tags_of(file);
                    tags.set("LYRICS", ["a".repeat(size)]);
                    tags.set("MY OWN TAG", ["a", "b"]);
                    let result = retag(file, &tags);
                    if size == 0 {
                        // MP4 can't tell this from no lyrics.
                        assert!(result.is_err());
                        continue;
                    }
                    let new = result.unwrap();
                    assert_eq!(mp4_sound(&new), mp4_sound(file));
                    assert_eq!(all(&tags_of(&new), "MY OWN TAG"), ["a", "b"]);
                }
            }
        }
    }

    /// ffmpeg can write tags of another kind to the same place. lofty would mix them up.
    #[test]
    fn refuses_other_kinds_of_tags() {
        let mut file = M4A.to_vec();
        let at = file.windows(4).position(|part| part == b"mdir").unwrap();
        file[at..at + 4].copy_from_slice(b"mdta");
        let error = retag(&file, &tags_of(M4A)).unwrap_err();
        assert!(matches!(error, Error::Unsupported(_)), "{error}");
    }

    #[test]
    fn refuses_numbers_that_dont_fit() {
        let mut tags = tags_of(M4A);
        tags.set("TRACKNUMBER", ["A1"]);
        assert!(matches!(retag(M4A, &tags), Err(Error::Lost(_))));
        // ID3 can have any text there.
        let mut tags = tags_of(MP3);
        tags.set("TRACKNUMBER", ["A1"]);
        assert_eq!(
            all(&tags_of(&retag(MP3, &tags).unwrap()), "TRACKNUMBER"),
            ["A1"]
        );
    }
}

#[test]
fn refuses_other_formats() {
    for file in [
        include_bytes!("silence/pcm.wav"),
        &include_bytes!("silence/tags.wv")[..],
        b"just some text that is not audio",
    ] {
        let error = retag(file, &Tags::default()).unwrap_err();
        assert!(matches!(error, Error::Unsupported(_)), "{error}");
    }
}

proptest! {
    /// A file with one wrong byte is either refused, or keeps its sound.
    #[test]
    fn survives_damage(which in 0..5_usize, at: prop::sample::Index, byte: u8) {
        let flac = Flac::default().comments(["TITLE=old"]).id3("x").build();
        let mut file = [MP3, M4A, VORBIS, OPUS, &flac][which].to_vec();
        let at = at.index(file.len().min(3000));
        file[at] = byte;
        let _ = stray_tags(&file);
        if let Ok(contents) = read(Cursor::new(&file)) {
            let mut tags = contents.tags;
            tags.set("TITLE", ["new"]);
            if let Ok(new) = retag(&file, &tags) {
                let after = read(Cursor::new(&new)).unwrap();
                prop_assert_eq!(all(&after.tags, "TITLE"), ["new"]);
                prop_assert_eq!(after.audio.duration, contents.audio.duration);
                for entry in tags.entries() {
                    if let Entry::Field { name, .. } = entry {
                        prop_assert_eq!(all(&after.tags, name), all(&tags, name));
                    }
                }
            }
        }
    }
}

const WAV: &[u8] = include_bytes!("silence/pcm.wav");
const AIFF: &[u8] = include_bytes!("silence/pcm.aiff");

/// A converted song, which has no tags yet.
fn converted() -> Vec<u8> {
    let new = Flac {
        md5: *b"the new checksum",
        audio: b"\xff\xf8new sound".into(),
        ..Flac::default()
    };
    new.build()
}

#[test]
fn a_converted_song_keeps_everything_but_the_sound() {
    let old = Flac {
        sample_rate: 96_000,
        bit_depth: 24,
        ..Flac::default()
    };
    let old = old
        .id3("only in ID3")
        .block(3, vec![1; 18])
        .comments([&b"ARTIST=Bj\xf6rk"[..], b"comment=one", b"COMMENT=two"])
        .block(2, b"riffold header".into())
        .block(2, b"abcdsomething else".into())
        .image(4, b"the back")
        .image(3, b"the front")
        .comments(["ALBUM=in another block"])
        .build();
    let new = move_tags(&old, &converted()).unwrap();
    let tags = tags_of(&new);
    let mut expected = tags_of(&old);
    expected.push("TITLE", "only in ID3");
    assert_eq!(tags, expected);
    assert!(tags.has_malformed());
    assert_eq!(all(&tags, "COMMENT"), ["one", "two"]);

    let contents = read(Cursor::new(&new)).unwrap();
    assert_eq!(contents.audio.md5, Some(*b"the new checksum"));
    assert_eq!(contents.audio.sample_rate, 44_100);
    assert!(!contents.audio.has_stray_id3);
    assert!(new.starts_with(b"fLaC") && new.ends_with(b"\xff\xf8new sound"));
    assert_eq!(cover_of(&new).unwrap(), b"the front");
    let contains = |part: &[u8]| new.windows(part.len()).any(|window| window == part);
    assert!(contains(b"the back") && contains(b"abcdsomething else"));
    assert!(!contains(b"old header") && !contains(&[1; 18]));
}

#[test]
fn songs_from_other_formats_keep_tags_and_pictures() {
    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::tag::{Tag, TagExt, TagType};

    for (file, kind) in [
        (ALAC, TagType::Mp4Ilst),
        (WAV, TagType::Id3v2),
        (AIFF, TagType::Id3v2),
    ] {
        let new = move_tags(file, &converted()).unwrap();
        assert_eq!(tags_of(&new), tags_of(file), "{kind:?}");
        assert_eq!(cover_of(&new), cover_of(file), "{kind:?}");

        let mut tag = Tag::new(kind);
        for (kind, content) in [
            (PictureType::CoverFront, &b"\xff\xd8\xfffront"[..]),
            (PictureType::CoverBack, b"\xff\xd8\xffback"),
        ] {
            let picture = Picture::unchecked(content.into())
                .pic_type(kind)
                .mime_type(MimeType::Jpeg);
            tag.push_picture(picture.build());
        }
        let mut old = Cursor::new(file.to_vec());
        tag.save_to(&mut old, WriteOptions::new()).unwrap();
        let new = move_tags(old.get_ref(), &converted()).unwrap();
        assert_eq!(cover_of(&new).unwrap(), b"\xff\xd8\xfffront", "{kind:?}");
        let back = b"\xff\xd8\xffback";
        assert!(new.windows(back.len()).any(|part| part == back), "{kind:?}");
    }
}

#[test]
fn keeps_a_cue_sheet_unless_it_would_be_wrong() {
    let mut old = Flac::default().block(5, vec![7; 396]);
    let new = move_tags(&old.build(), &converted()).unwrap();
    assert!(new.windows(396).any(|part| part == [7; 396]));
    // Now its numbers would be wrong.
    old.sample_rate = 88_200;
    let result = move_tags(&old.build(), &converted());
    assert!(matches!(result, Err(Error::Unsupported(_))), "{result:?}");
}
