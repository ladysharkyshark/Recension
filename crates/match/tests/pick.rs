//! Picks releases. Many of these are albums that an earlier version got wrong.

use std::collections::HashSet;
use std::time::Duration;

use proptest::prelude::*;
use recension_match::files::Song;
use recension_match::pick::{Doubt, IdDoubt, Verdict};
use recension_match::release::{Disc, Label, Track};
use recension_match::{Comparison, Files, Matches, Preferences, Release, pick};

/// Titles with their lengths in seconds.
type Songs = [(&'static str, f64)];

const SOUVLAKI: &Songs = &[
    ("Alison", 231.0),
    ("Machine Gun", 268.0),
    ("40 Days", 195.0),
    ("Sing", 289.0),
    ("Here She Comes", 141.0),
];

fn files(songs: &Songs) -> Files {
    let song = |(index, &(title, seconds)): (usize, &(&str, f64))| Song {
        title: title.to_owned(),
        disc: Some(1),
        number: Some(u32::try_from(index).unwrap() + 1),
        length: Duration::from_secs_f64(seconds),
        isrcs: Vec::new(),
    };
    Files {
        title: Some("Souvlaki".to_owned()),
        artist: Some("Slowdive".to_owned()),
        songs: songs.iter().enumerate().map(song).collect(),
        ..Files::default()
    }
}

fn disc(format: &str, songs: &Songs) -> Disc {
    let track = |(index, &(title, seconds)): (usize, &(&str, f64))| Track {
        title: title.to_owned(),
        position: u32::try_from(index).unwrap() + 1,
        length: Some(Duration::from_secs_f64(seconds)),
        ..Track::default()
    };
    Disc {
        format: Some(format.to_owned()),
        title: String::new(),
        tracks: songs.iter().enumerate().map(track).collect(),
    }
}

fn release(id: &str, songs: &Songs) -> Release {
    Release {
        id: id.to_owned(),
        title: "Souvlaki".to_owned(),
        artist: "Slowdive".to_owned(),
        is_official: true,
        discs: vec![disc("CD", songs)],
        ..Release::default()
    }
}

fn shifted(songs: &Songs, seconds: f64) -> Vec<(&'static str, f64)> {
    songs
        .iter()
        .map(|&(title, length)| (title, length + seconds))
        .collect()
}

fn pick_from(files: &Files, releases: &[Release]) -> Matches {
    pick(files, releases.to_vec(), &Preferences::default())
}

fn winner(matches: &Matches) -> &str {
    &matches.candidates[0].release.id
}

fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

#[test]
fn one_fitting_release_is_picked() {
    let matches = pick_from(&files(SOUVLAKI), &[release("a", SOUVLAKI)]);
    assert_eq!(matches.verdict, Verdict::Picked);
    let reasons: Vec<_> = matches.candidates[0]
        .comparison
        .reasons()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(reasons, ["same 5 tracks", "lengths within 1 second"]);
}

#[test]
fn nothing_to_pick_from_is_no_match() {
    let matches = pick_from(&files(SOUVLAKI), &[]);
    assert_eq!(matches.verdict, Verdict::NoMatch);
    let matches = pick_from(&Files::default(), &[Release::default()]);
    assert_eq!(matches.verdict, Verdict::NoMatch);
}

#[test]
fn another_album_is_no_match() {
    let mut other = release(
        "a",
        &[("Money", 382.0), ("Time", 413.0), ("Us and Them", 462.0)],
    );
    other.title = "The Dark Side of the Moon".to_owned();
    other.artist = "Pink Floyd".to_owned();
    let matches = pick_from(&files(SOUVLAKI), &[other]);
    assert_eq!(matches.verdict, Verdict::NoMatch);
}

/// Homogenic has 13 editions with the same lengths.
#[test]
fn equal_editions_are_settled_by_preference_and_need_a_look() {
    let edition = |id, country, date: &str| Release {
        countries: vec![String::from(country)],
        date: some(date),
        ..release(id, SOUVLAKI)
    };
    let mut bootleg = edition("bootleg", "US", "1990");
    bootleg.is_official = false;
    let editions = [
        edition("british", "GB", "1993-05-17"),
        edition("american", "US", "1994-02-08"),
        edition("american again", "US", "2005"),
        edition("vague", "US", "1994"),
        bootleg,
    ];
    let matches = pick_from(&files(SOUVLAKI), &editions);
    let order: Vec<_> = matches
        .candidates
        .iter()
        .map(|candidate| &*candidate.release.id)
        .collect();
    assert_eq!(
        order,
        ["american", "vague", "american again", "british", "bootleg"]
    );
    assert_eq!(matches.verdict, Verdict::Check(Doubt::Close(5)));

    let nowhere = Preferences {
        countries: Vec::new(),
    };
    let matches = pick(&files(SOUVLAKI), editions.to_vec(), &nowhere);
    assert_eq!(winner(&matches), "british");
}

#[test]
fn lengths_tell_editions_apart() {
    let releases = [
        release("remaster", &shifted(SOUVLAKI, 2.5)),
        release("original", &shifted(SOUVLAKI, 0.2)),
    ];
    let matches = pick_from(&files(SOUVLAKI), &releases);
    assert_eq!(winner(&matches), "original");
    assert_eq!(matches.verdict, Verdict::Picked);
}

#[test]
fn barcodes_tell_editions_apart() {
    let with_barcode = |id, barcode| Release {
        barcode: some(barcode),
        ..release(id, SOUVLAKI)
    };
    let files = Files {
        barcode: some("0606949354428"),
        ..files(SOUVLAKI)
    };
    let releases = [with_barcode("a", "5099"), with_barcode("b", "606949354428")];
    let matches = pick_from(&files, &releases);
    assert_eq!(winner(&matches), "b");
    assert_eq!(matches.verdict, Verdict::Picked);
}

#[test]
fn details_never_make_up_for_wrong_tracks() {
    let files = Files {
        barcode: some("123"),
        date: some("1993-05-17"),
        label: some("Creation"),
        catalog_number: some("CRECD 139"),
        media: some("CD"),
        ..files(SOUVLAKI)
    };
    let wrong = Release {
        barcode: files.barcode.clone(),
        date: files.date.clone(),
        labels: vec![Label {
            name: files.label.clone(),
            catalog_number: files.catalog_number.clone(),
        }],
        ..release(
            "wrong",
            &[
                ("Alison", 231.0),
                ("So Tired", 240.0),
                ("Missing You", 250.0),
            ],
        )
    };
    let mut right = release("right", SOUVLAKI);
    right.discs[0].format = some("Digital Media");
    let matches = pick_from(&files, &[wrong, right]);
    assert_eq!(winner(&matches), "right");
}

/// Opeth's Pale Communion is a CD and a Blu-ray with the same songs and more.
#[test]
fn videos_arent_missing() {
    let mut set = release("set", SOUVLAKI);
    let extras = [("Alison (live)", 240.0), ("Interview", 900.0)];
    set.discs
        .push(disc("Blu-ray", &[SOUVLAKI, &extras].concat()));
    let matches = pick_from(&files(SOUVLAKI), &[set]);
    assert_eq!(matches.verdict, Verdict::Picked);
    assert_eq!(matches.candidates[0].comparison.videos, 1);

    // Unless that's all there is.
    let mut only_video = release("video", SOUVLAKI);
    only_video.discs[0].format = some("DVD-Video");
    let matches = pick_from(&files(SOUVLAKI), &[only_video]);
    assert_eq!(matches.verdict, Verdict::Picked);
}

/// Ye's Graduation lost to a fan edition with the right number of tracks.
#[test]
fn the_number_of_tracks_isnt_everything() {
    let mut fan_edition = release(
        "fan edition",
        &[
            ("Alison (Rework)", 260.0),
            ("Machine Gun (Rework)", 201.0),
            ("40 Days (Rework)", 222.0),
            ("Sing (Rework)", 180.0),
            ("Here She Comes (Rework)", 199.0),
        ],
    );
    fan_edition.title = "Souvlaki Reworked".to_owned();
    fan_edition.artist = "A Fan".to_owned();
    let bonus = [SOUVLAKI, &[("Bonus", 200.0)]].concat();
    let matches = pick_from(&files(SOUVLAKI), &[fan_edition, release("bonus", &bonus)]);
    assert_eq!(winner(&matches), "bonus");
    assert_eq!(matches.verdict, Verdict::Confirm);
}

/// Rumours, Tusk, Nevermind and others.
#[test]
fn remaster_in_every_title_is_fine() {
    let mut files = files(SOUVLAKI);
    files.title = some("Souvlaki (2001 Remaster)");
    for song in &mut files.songs {
        song.title += " - 2001 Remaster";
    }
    let matches = pick_from(&files, &[release("a", SOUVLAKI)]);
    assert_eq!(matches.verdict, Verdict::Picked);
}

/// Mob Rules on vinyl lost to a CD with worse lengths.
#[test]
fn missing_lengths_arent_wrong_lengths() {
    let mut vinyl = release("vinyl", SOUVLAKI);
    for track in &mut vinyl.discs[0].tracks {
        track.length = None;
    }
    let wrong = release("wrong", &shifted(SOUVLAKI, 4.0));
    let matches = pick_from(&files(SOUVLAKI), &[wrong.clone(), vinyl.clone()]);
    assert_eq!(winner(&matches), "vinyl");
    let right = release("right", SOUVLAKI);
    let matches = pick_from(&files(SOUVLAKI), &[wrong, vinyl, right]);
    assert_eq!(winner(&matches), "right");
}

/// Waketh's Love is only 30 seconds of every song.
#[test]
fn previews_need_a_look() {
    let mut files = files(SOUVLAKI);
    for song in &mut files.songs {
        song.length = Duration::from_secs(30);
    }
    let matches = pick_from(&files, &[release("a", SOUVLAKI)]);
    assert_eq!(matches.verdict, Verdict::Check(Doubt::PoorFit));
}

#[test]
fn incomplete_albums_wait_for_confirmation() {
    let one_less = files(&SOUVLAKI[1..]);
    let matches = pick_from(&one_less, &[release("a", SOUVLAKI)]);
    assert_eq!(matches.verdict, Verdict::Confirm);
    let comparison = &matches.candidates[0].comparison;
    assert_eq!(comparison.missing.len(), 1);
    assert_eq!(comparison.missing[0].track, 0);

    let matches = pick_from(&files(SOUVLAKI), &[release("a", &SOUVLAKI[1..])]);
    assert_eq!(matches.verdict, Verdict::Confirm);
    assert_eq!(matches.candidates[0].comparison.extra, [0]);
}

#[test]
fn an_id_in_the_files_stays() {
    let files = Files {
        release: some("tagged"),
        ..files(SOUVLAKI)
    };
    let releases = [
        release("tagged", &shifted(SOUVLAKI, 5.0)),
        release("other", SOUVLAKI),
    ];
    let matches = pick_from(&files, &releases);
    assert_eq!(winner(&matches), "tagged");
    // Lengths alone don't prove that it's wrong.
    assert_eq!(matches.verdict, Verdict::Kept(None));

    let releases = [release("tagged", &SOUVLAKI[1..])];
    let matches = pick_from(&files, &releases);
    assert_eq!(matches.verdict, Verdict::Kept(Some(IdDoubt::Tracks)));
}

/// Burial and 1000 gecs have the lengths and barcode of another edition.
#[test]
fn an_id_is_doubtful_if_barcode_and_lengths_fit_another_release() {
    let files = Files {
        release: some("tagged"),
        barcode: some("222"),
        ..files(SOUVLAKI)
    };
    let mut tagged = release("tagged", &shifted(SOUVLAKI, 3.0));
    tagged.barcode = some("111");
    let mut better = release("better", SOUVLAKI);
    better.barcode = some("222");
    let doubt = Verdict::Kept(Some(IdDoubt::Better(1)));
    let matches = pick_from(&files, &[better.clone(), tagged.clone()]);
    assert_eq!(matches.verdict, doubt);

    for track in &mut tagged.discs[0].tracks {
        track.length = None;
    }
    let matches = pick_from(&files, &[better.clone(), tagged]);
    assert_eq!(matches.verdict, doubt);

    let mut same_lengths = release("tagged", SOUVLAKI);
    same_lengths.barcode = some("111");
    let matches = pick_from(&files, &[better, same_lengths]);
    assert_eq!(matches.verdict, Verdict::Kept(None));
}

#[test]
fn numbers_settle_equal_titles() {
    let interludes: &Songs = &[
        ("Interlude", 60.0),
        ("Interlude", 60.0),
        ("Interlude", 60.0),
    ];
    let mut files = files(interludes);
    files.songs.reverse();
    let comparison = Comparison::new(&files, &release("a", interludes));
    let tracks: Vec<_> = comparison
        .pairs
        .iter()
        .map(|pair| pair.track.track)
        .collect();
    assert_eq!(tracks, [2, 1, 0]);
}

const TITLES: [&str; 4] = ["Alison", "Sing", "Interlude", "40 Days"];

fn any_songs() -> impl Strategy<Value = Vec<(&'static str, f64)>> {
    prop::collection::vec((prop::sample::select(&TITLES[..]), 30.0..300.0), 0..8)
}

proptest! {
    #[test]
    fn everything_is_used_exactly_once(ours in any_songs(), theirs in any_songs()) {
        let comparison = Comparison::new(&files(&ours), &release("a", &theirs));
        let songs: HashSet<_> = comparison.pairs.iter().map(|pair| pair.song)
            .chain(comparison.extra.iter().copied()).collect();
        let tracks: HashSet<_> = comparison.pairs.iter().map(|pair| pair.track)
            .chain(comparison.missing.iter().copied()).collect();
        prop_assert_eq!(songs.len(), ours.len());
        prop_assert_eq!(tracks.len(), theirs.len());
        prop_assert_eq!(comparison.pairs.len() + comparison.extra.len(), ours.len());
        prop_assert_eq!(comparison.pairs.len() + comparison.missing.len(), theirs.len());
        prop_assert!((0.0..=1.0).contains(&comparison.fit()));
    }

    #[test]
    fn the_order_of_releases_doesnt_matter(
        ours in any_songs(),
        (sorted, shuffled) in prop::collection::vec((any_songs(), prop::sample::select(&["US", "GB"][..])), 0..6)
            .prop_map(|editions| editions.into_iter().enumerate().map(|(index, (songs, country))| Release {
                countries: vec![country.to_owned()],
                ..release(&index.to_string(), &songs)
            }).collect::<Vec<_>>())
            .prop_flat_map(|releases| (Just(releases.clone()), Just(releases).prop_shuffle())),
    ) {
        prop_assert_eq!(pick_from(&files(&ours), &sorted), pick_from(&files(&ours), &shuffled));
    }

    #[test]
    fn nothing_beats_a_perfect_release(ours in prop::collection::vec((prop::sample::select(&TITLES[..]), 30.0..300.0), 1..8), theirs in any_songs()) {
        let matches = pick_from(&files(&ours), &[release("0", &theirs), release("1", &ours)]);
        let perfect = matches.candidates.iter().find(|candidate| candidate.release.id == "1").unwrap();
        prop_assert!(perfect.comparison.is_complete());
        prop_assert!(matches.candidates[0].comparison.edition() <= perfect.comparison.edition() + 1e-9);
        prop_assert!(!matches!(matches.verdict, Verdict::NoMatch | Verdict::Confirm));
    }
}
