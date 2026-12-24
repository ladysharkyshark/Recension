//! Asks the real MusicBrainz. Run it with `--ignored`, but not too often.

use std::sync::atomic::AtomicBool;

use recension_musicbrainz::{Cache, Client, Pace, Query, SystemClock, Ureq};

#[test]
#[ignore = "needs a network"]
fn asks_the_real_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut client = Client {
        web: Ureq::default(),
        clock: SystemClock,
        pace: Pace::new(folder.path().join("pace")),
        cache: Cache::in_memory().unwrap(),
        refresh: false,
        cancel: &AtomicBool::new(false),
    };
    let query = Query::Album {
        title: "Beats, Rhymes and Life".to_owned(),
        artist: Some("A Tribe Called Quest".to_owned()),
        tracks: None,
        loose: true,
    };
    let found = client.search(&query).unwrap();
    let album = found.first().unwrap();
    let editions = client.editions(&album.group).unwrap();
    let edition = editions
        .iter()
        .find(|edition| edition.id == album.id)
        .unwrap();
    assert_eq!(client.release(&album.id).unwrap().as_ref(), Some(edition));

    let tracks = &edition.discs[0].tracks;
    let lengths: Option<Vec<_>> = tracks.iter().map(|track| track.length).collect();
    let same_lengths = client.search_lengths(&lengths.unwrap()).unwrap();
    assert!(same_lengths.iter().any(|found| found.group == album.group));

    let nothing = "00000000-0000-4000-8000-000000000000";
    assert_eq!(client.release(nothing).unwrap(), None);
}
