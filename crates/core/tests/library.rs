//! Builds small libraries and checks how they are sorted out.

use std::path::PathBuf;
use std::time::Duration;

use proptest::prelude::*;
use recension_core::library::{
    Album, AlbumOrder, Artist, CoverSource, Filter, Library, Unreadable,
};
use recension_core::problem::{Problem, ProblemKind};
use recension_core::tags::{Entry, Key, Tags};
use recension_core::track::{Audio, Codec, Track};

fn track(path: &str, fields: &[(&str, &str)]) -> Track {
    let mut tags = Tags::default();
    for &(name, value) in fields {
        tags.push(name, value);
    }
    Track {
        path: path.into(),
        audio: Audio {
            codec: Codec::Flac,
            sample_rate: 44_100,
            bit_depth: Some(16),
            channels: 2,
            duration: Duration::from_secs(180),
            md5: None,
            has_picture: false,
            has_stray_id3: false,
        },
        tags,
    }
}

/// A track without anything wrong, as long as `x.lrc` and a cover are there.
fn complete(path: &str) -> Track {
    track(
        path,
        &[
            ("TITLE", "Title"),
            ("ARTIST", "Artist"),
            ("ALBUM", "Album"),
            ("ALBUMARTIST", "Artist"),
            ("TRACKNUMBER", "1"),
            ("MUSICBRAINZ_TRACKID", "recording"),
            ("MUSICBRAINZ_ALBUMID", "album"),
        ],
    )
}

fn library(tracks: Vec<Track>, other_files: &[&str]) -> Library {
    let other_files = other_files.iter().map(PathBuf::from).collect();
    Library::new(tracks, other_files, Vec::new())
}

/// The paths of each album's tracks.
fn paths(library: &Library) -> Vec<Vec<&str>> {
    let of = |album: &Album| {
        library.tracks()[album.tracks.clone()]
            .iter()
            .map(|track| track.track.path.to_str().unwrap())
            .collect()
    };
    library.albums().iter().map(of).collect()
}

fn problems_of(track: Track, other_files: &[&str]) -> Vec<Problem> {
    library(vec![track], other_files).tracks()[0]
        .problems
        .clone()
}

mod albums {
    use super::*;

    #[test]
    fn discs_in_their_own_folders_are_one_album() {
        let disc = |path, disc| {
            let fields = [("ALBUM", "A"), ("DISCNUMBER", disc), ("TRACKNUMBER", "1")];
            track(path, &fields)
        };
        let library = library(
            vec![
                disc("X/A/Disc 2/1.flac", "2"),
                disc("X/A/Disc 1/1.flac", "1"),
            ],
            &["X/A/cover.jpg"],
        );
        assert_eq!(
            paths(&library),
            [["X/A/Disc 1/1.flac", "X/A/Disc 2/1.flac"]]
        );
        assert_eq!(library.albums()[0].folder, PathBuf::from("X/A"));
        assert!(library.albums()[0].problems.is_empty());
    }

    #[test]
    fn copies_in_different_folders_stay_separate() {
        let library = library(vec![complete("A/1.flac"), complete("B/1.flac")], &[]);
        assert_eq!(paths(&library), [["A/1.flac"], ["B/1.flac"]]);
    }

    #[test]
    fn a_folder_can_hold_several_albums() {
        let library = library(
            vec![
                track("1.flac", &[("ALBUM", "B")]),
                track("2.flac", &[("ALBUM", "A")]),
                track("3.flac", &[("ALBUM", "b")]),
            ],
            &[],
        );
        assert_eq!(paths(&library), [vec!["2.flac"], vec!["1.flac", "3.flac"]]);
    }

    #[test]
    fn a_track_that_lost_its_id_stays_in_its_album() {
        let lost = track("A/2.flac", &[("ALBUM", "Album"), ("ALBUMARTIST", "Artist")]);
        let library = library(vec![complete("A/1.flac"), lost], &[]);
        assert_eq!(paths(&library), [["A/1.flac", "A/2.flac"]]);
        let missing_id = Problem::NoAlbumId;
        assert!(!library.tracks()[0].problems.contains(&missing_id));
        assert!(library.tracks()[1].problems.contains(&missing_id));
    }

    #[test]
    fn a_track_without_id_is_not_put_into_one_of_two_candidates() {
        let edition = |path, id| track(path, &[("ALBUM", "Album"), ("MUSICBRAINZ_ALBUMID", id)]);
        let library = library(
            vec![
                edition("1.flac", "one"),
                edition("2.flac", "two"),
                track("3.flac", &[("ALBUM", "Album")]),
            ],
            &[],
        );
        assert_eq!(library.albums().len(), 3);
    }

    #[test]
    fn a_compilation_has_no_artist_unless_tagged() {
        let by = |path, artist| track(path, &[("ALBUM", "A"), ("ARTIST", artist)]);
        let mixed = library(vec![by("1.flac", "x"), by("2.flac", "y")], &[]);
        assert_eq!(mixed.albums().len(), 1);
        assert_eq!(mixed.albums()[0].artist, None);

        let same = library(vec![by("1.flac", "x"), by("2.flac", "x")], &[]);
        assert_eq!(same.albums()[0].artist.as_deref(), Some("x"));
    }

    #[test]
    fn sorts_by_artist_then_original_year() {
        let album = |path, artist, sort, date, original| {
            track(
                path,
                &[
                    ("ALBUM", path),
                    ("ALBUMARTIST", artist),
                    ("ALBUMARTISTSORT", sort),
                    ("DATE", date),
                    ("ORIGINALDATE", original),
                ],
            )
        };
        let library = library(
            vec![
                album(
                    "late/1.flac",
                    "The Beatles",
                    "Beatles, The",
                    "1987",
                    "1969-09-26",
                ),
                album("abba/1.flac", "ABBA", "ABBA", "2001", ""),
                album(
                    "early/1.flac",
                    "The Beatles",
                    "Beatles, The",
                    "2009",
                    "1963",
                ),
                track("none/1.flac", &[]),
            ],
            &[],
        );
        let folders: Vec<_> = library.albums().iter().map(|a| a.folder.clone()).collect();
        assert_eq!(
            folders,
            ["abba", "early", "late", "none"].map(PathBuf::from)
        );
        let years: Vec<_> = library.albums().iter().map(|a| a.year).collect();
        assert_eq!(years, [Some(2001), Some(1963), Some(1969), None]);
    }

    #[test]
    fn sorts_by_title_or_newest_year() {
        let album = |title, date| track(title, &[("ALBUM", title), ("DATE", date)]);
        let tracks = vec![
            album("Émilie", "1990"),
            album("dub", "2010"),
            album("Zebra", ""),
            track("none", &[]),
        ];
        let library = library(tracks, &[]);
        let sorted = |order| {
            let mut positions: Vec<_> = (0..4).collect();
            library.sort_albums(&mut positions, order);
            let title = |&position: &usize| library.albums()[position].title.as_deref();
            positions.iter().map(title).collect::<Vec<_>>()
        };
        let [emilie, dub, zebra] = ["Émilie", "dub", "Zebra"].map(Some);
        assert_eq!(sorted(AlbumOrder::Title), [dub, emilie, zebra, None]);
        assert_eq!(sorted(AlbumOrder::Year), [dub, emilie, zebra, None]);
        assert_eq!(sorted(AlbumOrder::Artist), [emilie, dub, zebra, None]);
    }

    #[test]
    fn knows_which_tags_the_tracks_share() {
        let library = library(
            vec![
                track(
                    "1.flac",
                    &[
                        ("Album", "A"),
                        ("TITLE", "x"),
                        ("GENRE", "a"),
                        ("GENRE", "b"),
                    ],
                ),
                track(
                    "2.flac",
                    &[
                        ("GENRE", "a"),
                        ("GENRE", "b"),
                        ("TITLE", "y"),
                        ("ALBUM", "A"),
                        ("MOOD", "z"),
                    ],
                ),
            ],
            &[],
        );
        let shared = library.shared_tags(&library.albums()[0]);
        let shared: Vec<_> = shared
            .iter()
            .map(|(name, value)| (&name[..], value.as_deref()))
            .collect();
        assert_eq!(
            shared,
            [
                ("ALBUM", Some("A")),
                ("TITLE", None),
                ("GENRE", Some("a\nb")),
                ("MOOD", None),
            ]
        );
    }

    #[test]
    fn adds_up_the_tracks() {
        let library = library(vec![complete("a/1.flac"), complete("a/2.flac")], &[]);
        let duration = library.duration(&library.albums()[0]);
        assert_eq!(duration, Duration::from_secs(360));
    }

    #[test]
    fn a_format_is_shared_by_all_tracks() {
        let mut tracks = vec![complete("a/1.flac"), complete("a/2.flac")];
        let same = library(tracks.clone(), &[]);
        let rate = |library: &Library| {
            let audio = library.shared_format(&library.albums()[0]);
            audio.map(|audio| audio.sample_rate)
        };
        assert_eq!(rate(&same), Some(44_100));
        tracks[1].audio.sample_rate = 48_000;
        assert_eq!(rate(&library(tracks, &[])), None);
    }

    #[test]
    fn positions_have_two_digits() {
        let position = |fields| {
            let library = library(vec![track("1.flac", fields)], &[]);
            library.tracks()[0].position()
        };
        let both = position(&[("TRACKNUMBER", "7/12"), ("DISCNUMBER", "2")]);
        assert_eq!(both.as_deref(), Some("2-07"));
        assert_eq!(position(&[("TRACKNUMBER", "7")]).as_deref(), Some("07"));
        assert_eq!(position(&[("DISCNUMBER", "2")]), None);
    }

    #[test]
    fn an_unnumbered_disc_is_the_first() {
        let library = library(
            vec![
                track("a.flac", &[("TRACKNUMBER", "1"), ("DISCNUMBER", "2")]),
                track("b.flac", &[("TRACKNUMBER", "1")]),
            ],
            &[],
        );
        assert_eq!(paths(&library), [["b.flac", "a.flac"]]);
    }

    #[test]
    fn sorts_tracks_by_number_rather_than_name() {
        let numbered = |path, number| track(path, &[("TRACKNUMBER", number)]);
        let library = library(
            vec![
                track("a.flac", &[]),
                numbered("b.flac", "10/12"),
                numbered("c.flac", "9/12"),
            ],
            &[],
        );
        assert_eq!(paths(&library), [["c.flac", "b.flac", "a.flac"]]);
    }
}

mod artists {
    use super::*;

    /// Names with the positions of their albums and tracks.
    fn summary(artists: &[Artist]) -> Vec<(Option<&str>, &[usize], &[usize])> {
        artists
            .iter()
            .map(|a| (a.name.as_deref(), &a.albums[..], &a.tracks[..]))
            .collect()
    }

    fn names(artists: &[Artist]) -> Vec<Option<&str>> {
        artists
            .iter()
            .map(|artist| artist.name.as_deref())
            .collect()
    }

    #[test]
    fn guests_only_have_their_own_tracks() {
        let library = library(
            vec![
                track(
                    "a/1.flac",
                    &[
                        ("ALBUM", "A"),
                        ("ALBUMARTIST", "Massive Attack"),
                        ("ARTIST", "Massive Attack"),
                        ("TRACKNUMBER", "1"),
                    ],
                ),
                track(
                    "a/2.flac",
                    &[
                        ("ALBUM", "A"),
                        ("ALBUMARTIST", "Massive Attack"),
                        ("ARTIST", "Massive Attack feat. Horace Andy"),
                        ("ARTISTS", "Massive Attack"),
                        ("ARTISTS", "Horace Andy"),
                        ("TRACKNUMBER", "2"),
                    ],
                ),
            ],
            &[],
        );
        assert_eq!(
            summary(&library.album_artists()),
            [(Some("Massive Attack"), &[0][..], &[0, 1][..])]
        );
        assert_eq!(
            summary(&library.track_artists()),
            [
                (Some("Horace Andy"), &[0][..], &[1][..]),
                (Some("Massive Attack"), &[0][..], &[0, 1][..]),
            ]
        );
    }

    #[test]
    fn joined_names_stay_whole() {
        let song = track("1.flac", &[("ARTIST", "Simon & Garfunkel")]);
        let library = library(vec![song], &[]);
        assert_eq!(names(&library.track_artists()), [Some("Simon & Garfunkel")]);
    }

    #[test]
    fn artists_can_be_searched_by_name() {
        let artist = |name: Option<&str>| Artist {
            name: name.map(str::to_owned),
            albums: vec![0],
            tracks: vec![0],
        };
        let bjork = artist(Some("Björk Guðmundsdóttir"));
        assert!(bjork.matches("gudmund BJORK"));
        assert!(bjork.matches(""));
        assert!(!bjork.matches("bjork trio"));
        assert!(artist(None).matches(" "));
        assert!(!artist(None).matches("a"));
    }

    #[test]
    fn spellings_of_one_name_are_one_artist() {
        let by = |path, album, artist| {
            track(
                path,
                &[("ALBUM", album), ("ARTISTS", artist), ("ARTIST", artist)],
            )
        };
        let library = library(
            vec![by("a/1.flac", "A", "Björk"), by("b/1.flac", "B", "BJORK")],
            &[],
        );
        let expected = [(Some("Björk"), &[0, 1][..], &[0, 1][..])];
        assert_eq!(summary(&library.album_artists()), expected);
        assert_eq!(summary(&library.track_artists()), expected);
    }

    #[test]
    fn both_lists_sort_the_beatles_under_b() {
        let song = |path, artist, sort| {
            let fields = [("ALBUM", path), ("ARTIST", artist), ("ALBUMARTIST", artist)];
            let mut song = track(path, &fields);
            song.tags.push("ALBUMARTISTSORT", sort);
            song
        };
        let library = library(
            vec![
                song("1.flac", "The Beatles", "Beatles, The"),
                song("2.flac", "Caribou", ""),
                song("3.flac", "ABBA", "ABBA"),
                track("4.flac", &[]),
            ],
            &[],
        );
        let expected = [Some("ABBA"), Some("The Beatles"), Some("Caribou"), None];
        assert_eq!(names(&library.album_artists()), expected);
        assert_eq!(names(&library.track_artists()), expected);
    }
}

mod problems {
    use super::*;

    #[test]
    fn a_complete_track_has_none() {
        assert_eq!(problems_of(complete("A/1.flac"), &["A/1.lrc"]), []);
    }

    /// `morg` only saw one of the two.
    #[test]
    fn finds_both_lrc_and_txt() {
        for files in [["A/1.lrc", "A/1.txt"], ["A/1.txt", "A/1.lrc"]] {
            let library = library(vec![complete("A/1.flac")], &files);
            let track = &library.tracks()[0];
            assert_eq!(track.lyrics, ["A/1.lrc", "A/1.txt"].map(PathBuf::from));
            assert_eq!(track.problems, []);
        }
    }

    #[test]
    fn tells_unsynced_lyrics_from_none() {
        let embedded = |lyrics| {
            let mut track = complete("A/1.flac");
            track.tags.push("LYRICS", lyrics);
            problems_of(track, &[])
        };
        assert_eq!(embedded("[00:01.00] La"), []);
        assert_eq!(embedded("La la"), [Problem::UnsyncedLyrics]);
        assert_eq!(embedded(" "), [Problem::NoLyrics]);

        let beside = |file| problems_of(complete("A/1.flac"), &[file]);
        assert_eq!(beside("A/1.txt"), [Problem::UnsyncedLyrics]);
        assert_eq!(beside("A/2.lrc"), [Problem::NoLyrics]);
        assert_eq!(beside("B/1.lrc"), [Problem::NoLyrics]);
    }

    #[test]
    fn tells_embedded_covers_from_none() {
        let album = |has_picture, files: &[&str]| {
            let mut track = complete("A/1.flac");
            track.audio.has_picture = has_picture;
            library(vec![track], files).albums()[0].problems.clone()
        };
        assert_eq!(album(false, &["A/Folder.jpg"]), []);
        assert_eq!(
            album(false, &["A/back.jpg", "cover.jpg"]),
            [Problem::NoCover]
        );
        assert_eq!(album(true, &[]), [Problem::EmbeddedCoverOnly]);
    }

    #[test]
    fn looks_for_covers_in_the_folder_first() {
        let mut second = complete("A/2.flac");
        second.audio.has_picture = true;
        let library = library(vec![complete("A/1.flac"), second], &["A/cover.jpg"]);
        assert_eq!(
            library.cover_sources(&library.albums()[0]),
            [
                CoverSource::File("A/cover.jpg".into()),
                CoverSource::Embedded("A/2.flac".into()),
            ]
        );
    }

    #[test]
    fn wants_16_bit_flac_at_44_1_or_48_khz() {
        let is_fine = |codec, sample_rate, bit_depth| {
            let mut track = complete("A/1.flac");
            track.audio.codec = codec;
            track.audio.sample_rate = sample_rate;
            track.audio.bit_depth = bit_depth;
            !problems_of(track, &["A/1.lrc"]).contains(&Problem::NonstandardFormat)
        };
        assert!(is_fine(Codec::Flac, 44_100, Some(16)));
        assert!(is_fine(Codec::Flac, 48_000, Some(16)));
        assert!(is_fine(Codec::Mp3, 32_000, None));
        assert!(!is_fine(Codec::Flac, 44_100, Some(24)));
        assert!(!is_fine(Codec::Flac, 96_000, Some(16)));
        assert!(!is_fine(Codec::Alac, 44_100, Some(16)));
    }

    #[test]
    fn describes_an_album_with_its_tracks() {
        let mut second = complete("a/2.flac");
        second.audio.sample_rate = 96_000;
        let library = library(vec![complete("a/1.flac"), second], &[]);
        let album = &library.albums()[0];
        assert_eq!(
            library.describe_problems(album),
            "no cover, no lyrics, needs converting (1)"
        );
        assert_eq!(
            library.problem_kinds(album),
            [
                (ProblemKind::Lyrics, 2),
                (ProblemKind::Cover, 2),
                (ProblemKind::Format, 1),
            ]
        );
    }

    #[test]
    fn reports_missing_and_damaged_tags() {
        let mut bare = track("A/1.flac", &[]);
        bare.tags = Tags::from_iter([Entry::Malformed(b"TITLE".to_vec())]);
        bare.audio.has_stray_id3 = true;
        assert_eq!(
            problems_of(bare, &["A/1.lrc"]),
            [
                Problem::NoRecordingId,
                Problem::NoAlbumId,
                Problem::MissingTag(Key::Title),
                Problem::MissingTag(Key::Artist),
                Problem::MissingTag(Key::Album),
                Problem::MissingTag(Key::TrackNumber),
                Problem::StrayId3,
                Problem::MalformedTags,
            ]
        );
    }
}

mod finding {
    use super::*;

    fn sample() -> Library {
        let song = |path, title, artist, album| {
            track(
                path,
                &[("TITLE", title), ("ARTIST", artist), ("ALBUM", album)],
            )
        };
        Library::new(
            vec![
                song("a/1.flac", "Jóga", "Björk", "Homogenic"),
                song("a/2.flac", "Hunter", "Björk", "Homogenic"),
                song("b/1.flac", "Don’t Stop", "Someone", "Songs"),
            ],
            vec!["a/1.lrc".into(), "b/cover.png".into()],
            vec![Unreadable {
                path: "b/Broken.flac".into(),
                error: "not FLAC".into(),
            }],
        )
    }

    /// Counts of albums, tracks and unreadable files.
    fn counts(text: &str, problem: Option<ProblemKind>) -> [usize; 3] {
        let found = sample().find(Filter { text, problem });
        [
            found.albums.len(),
            found.tracks.len(),
            found.unreadable.len(),
        ]
    }

    #[test]
    fn an_empty_filter_finds_everything() {
        assert_eq!(counts("", None), [2, 3, 1]);
        assert_eq!(counts("  ", None), [2, 3, 1]);
    }

    #[test]
    fn every_word_has_to_match_somewhere() {
        assert_eq!(counts("BJORK joga", None), [1, 1, 0]);
        assert_eq!(counts("homo björk", None), [1, 2, 0]);
        assert_eq!(counts("björk songs", None), [0, 0, 0]);
        assert_eq!(counts("don't", None), [1, 1, 0]);
        assert_eq!(counts("broken", None), [0, 0, 1]);
    }

    /// Its name in the list of artists isn't always how the track credits it.
    #[test]
    fn finds_every_artist_of_a_track() {
        let fields = [
            ("ARTIST", "Ms. Lauryn Hill"),
            ("ARTISTS", "Lauryn Hill & Co"),
        ];
        let library = library(vec![track("1.flac", &fields)], &[]);
        let found = library.find(Filter {
            text: "co",
            problem: None,
        });
        assert_eq!(found.tracks, [0]);
    }

    #[test]
    fn filters_by_problem() {
        assert_eq!(counts("", Some(ProblemKind::Lyrics)), [2, 2, 0]);
        assert_eq!(counts("björk", Some(ProblemKind::Lyrics)), [1, 1, 0]);
        // The album lacks the cover, so all of its tracks match.
        assert_eq!(counts("", Some(ProblemKind::Cover)), [1, 2, 0]);
        assert_eq!(counts("", Some(ProblemKind::Unreadable)), [0, 0, 1]);
    }

    #[test]
    fn counts_problems() {
        let library = sample();
        let counts = ProblemKind::ALL.map(|kind| library.count(kind));
        assert_eq!(counts, [2, 1, 3, 0, 3, 1]);
    }
}

/// Tracks with few enough different values that they often collide.
fn any_track() -> impl Strategy<Value = Track> {
    let folder = prop::sample::select(vec!["", "A/", "A/CD 1/", "A/CD 2/", "B/"]);
    let value = || prop::sample::select(vec!["", "x", "X", "y"]);
    let number = prop::sample::select(vec!["", "1", "2", "2/3"]);
    (folder, 0..50, value(), value(), value(), number).prop_map(
        |(folder, file, album, artist, id, number)| {
            let fields = [
                ("ALBUM", album),
                ("ALBUMARTIST", artist),
                ("ARTISTS", album),
                ("ARTISTS", id),
                ("MUSICBRAINZ_ALBUMID", id),
                ("TRACKNUMBER", number),
            ];
            track(&format!("{folder}{file}.flac"), &fields)
        },
    )
}

proptest! {
    #[test]
    fn every_track_ends_up_in_exactly_one_album(tracks in prop::collection::vec(any_track(), 0..30)) {
        let mut before: Vec<_> = tracks.iter().map(|track| track.path.clone()).collect();
        let library = library(tracks, &[]);

        let mut next = 0;
        for (index, album) in library.albums().iter().enumerate() {
            prop_assert_eq!(album.tracks.start, next);
            prop_assert!(!album.tracks.is_empty());
            next = album.tracks.end;
            for track in &library.tracks()[album.tracks.clone()] {
                prop_assert_eq!(track.album, index);
            }
        }
        prop_assert_eq!(next, library.tracks().len());

        let mut after: Vec<_> = library.tracks().iter().map(|t| t.track.path.clone()).collect();
        before.sort();
        after.sort();
        prop_assert_eq!(before, after);
    }

    #[test]
    fn every_track_has_an_artist(tracks in prop::collection::vec(any_track(), 0..30)) {
        let library = library(tracks, &[]);
        for artists in [library.album_artists(), library.track_artists()] {
            let mut found = vec![false; library.tracks().len()];
            for artist in &artists {
                prop_assert!(artist.tracks.is_sorted_by(|a, b| a < b));
                prop_assert!(artist.albums.is_sorted_by(|a, b| a < b));
                for &track in &artist.tracks {
                    found[track] = true;
                    prop_assert!(artist.albums.contains(&library.tracks()[track].album));
                }
            }
            prop_assert!(found.into_iter().all(|found| found));
        }
    }

    #[test]
    fn the_order_of_files_does_not_matter(
        (tracks, shuffled) in prop::collection::btree_map(0..50, any_track(), 0..20)
            .prop_map(|tracks| {
                // Paths are unique in a real library.
                tracks
                    .into_iter()
                    .map(|(file, mut track)| {
                        track.path.set_file_name(format!("{file}.flac"));
                        track
                    })
                    .collect::<Vec<_>>()
            })
            .prop_flat_map(|tracks| (Just(tracks.clone()), Just(tracks).prop_shuffle()))
    ) {
        let (one, other) = (library(tracks, &[]), library(shuffled, &[]));
        prop_assert_eq!(paths(&one), paths(&other));
        prop_assert_eq!(one.album_artists(), other.album_artists());
        prop_assert_eq!(one.track_artists(), other.track_artists());
    }
}
