//! Asks the real servers. Run it with `--ignored`, but not too often.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use recension_web::{Client, Song, connect};

#[test]
#[ignore = "needs a network"]
fn asks_the_real_ones() {
    let client = Client {
        transport: connect(),
        cancel: &AtomicBool::new(false),
    };
    let song = Song {
        artist: "Slowdive",
        title: "Alison",
        isrc: None,
        length: Duration::from_secs(231),
    };
    let lyrics = client.lyrics(&song).unwrap().unwrap();
    assert!(lyrics.to_lowercase().contains("alison"), "{lyrics}");
    let nonsense = Song {
        artist: "zxcvbnm qwertz",
        title: "asdfghjkl qwertz",
        ..song
    };
    assert_eq!(client.lyrics(&nonsense).unwrap(), None);

    // Souvlaki.
    let group = "46482030-ef12-319c-9c5a-5d04c39d574b";
    let nothing = "00000000-0000-4000-8000-000000000000";
    assert_eq!(client.cover(nothing, nothing).unwrap(), None);
    let cover = client.cover(nothing, group).unwrap().unwrap();
    assert!(cover.content.starts_with(b"\xff\xd8"));
}
