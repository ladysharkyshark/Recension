//! Saved answers from MusicBrainz, for tests that run a whole program.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use recension_musicbrainz::api::ClientBuilder;
use recension_musicbrainz::api::config::{Contact, Throttle, Timeouts, UserAgent};
use recension_musicbrainz::api::transport::{
    BlockingTransport, Headers, HttpRequest, RawResponse, TransportError,
};
use recension_musicbrainz::{Cache, Client};
use serde_json::{Value, json};

use crate::flac::Flac;

/// The release group.
pub const GROUP: &str = "aaaaaaaa-0000-4000-8000-000000000000";
/// The American edition.
pub const FIRST: &str = "aaaaaaaa-0000-4000-8000-000000000001";
/// The Japanese edition.
pub const SECOND: &str = "aaaaaaaa-0000-4000-8000-000000000002";

/// Answers every request with this.
struct Always(Value);

impl BlockingTransport for Always {
    fn send(&self, _: HttpRequest, _: &Timeouts, _: usize) -> Result<RawResponse, TransportError> {
        let body = self.0.to_string().into_bytes();
        Ok(RawResponse::new(200, Headers::new(), body))
    }
}

/// Saves what MusicBrainz would answer, so that the program doesn't have to ask.
/// There's an album with two editions, which only differ by country.
///
/// # Panics
///
/// If the folder can't be written.
pub fn save_answers(folder: &Path) {
    let release = |id: &str, country: &str| {
        json!({
            "id": id,
            "title": "Homogenic",
            "status": "Official",
            "date": "1997-09-22",
            "country": country,
            "release-group": {"id": GROUP, "title": "Homogenic"},
            "artist-credit": [{"name": "Björk", "artist": {
                "id": GROUP, "name": "Björk", "sort-name": "Björk",
            }}],
            "label-info": [{"catalog-number": "TPLP 71", "label": {
                "id": GROUP, "name": "One Little \x1b[31mIndian",
            }}],
            "media": [{"format": "CD", "track-count": 2, "tracks": [
                {"id": FIRST, "number": "1", "position": 1, "title": "Hunter", "length": 1000},
                {"id": SECOND, "number": "2", "position": 2, "title": "Jóga", "length": 1000},
            ]}],
        })
    };
    fs::create_dir_all(folder).unwrap();
    let cancel = AtomicBool::new(false);
    let client = |answer: Value| {
        let user_agent = UserAgent::new("test", "0", Contact::url("https://example.com"));
        let api = ClientBuilder::blocking()
            .user_agent(user_agent.unwrap())
            .transport(Arc::new(Always(answer)))
            // This never gets to the real one.
            .throttle(Throttle::disabled())
            .i_have_permission_to_exceed_rate_limit()
            .build();
        Client {
            api: api.unwrap(),
            cache: Cache::open(&folder.join("answers.db")).unwrap(),
            refresh: false,
            cancel: &cancel,
        }
    };
    let (first, second) = (release(FIRST, "US"), release(SECOND, "JP"));
    let id = |id: &str| id.parse().unwrap();
    client(first.clone()).release(id(FIRST)).unwrap();
    client(second.clone()).release(id(SECOND)).unwrap();
    client(first.clone()).credits(id(FIRST)).unwrap();
    client(second.clone()).credits(id(SECOND)).unwrap();
    client(json!({"release-count": 2, "release-offset": 0, "releases": [first, second]}))
        .editions(GROUP.parse().unwrap())
        .unwrap();
}

/// The songs of that album, without a release ID.
#[must_use]
pub fn album(titles: &[&str]) -> Vec<Vec<u8>> {
    let samples = [100, -100].repeat(44_100);
    let songs = titles.iter().enumerate().map(|(index, title)| {
        let tags = [
            format!("TITLE={title}"),
            format!("TRACKNUMBER={}", index + 1),
            "ARTIST=Björk".to_owned(),
            "ALBUM=Homogenic".to_owned(),
            format!("MUSICBRAINZ_RELEASEGROUPID={GROUP}"),
        ];
        Flac::default().comments(tags).sound(&samples).build()
    });
    songs.collect()
}

/// Writes the album into a folder, with a file that nobody needs. The songs have sound,
/// lyrics and a cover, so that an import doesn't have to go online for those. The
/// artist is misspelled.
///
/// # Panics
///
/// If the folder can't be written.
pub fn write_new_album(folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    let write = |name: &str, content: &[u8]| fs::write(folder.join(name), content).unwrap();
    let samples = [100, -100].repeat(44_100);
    for (index, title) in ["Hunter", "Jóga"].iter().enumerate() {
        let tags = [
            format!("TITLE={title}"),
            format!("TRACKNUMBER={}", index + 1),
            "ARTIST=Bjork".to_owned(),
            "ALBUM=Homogenic".to_owned(),
            format!("MUSICBRAINZ_RELEASEGROUPID={GROUP}"),
            "Comment=from example.com".to_owned(),
        ];
        let song = Flac::default().comments(tags).sound(&samples);
        write(&format!("{index}.flac"), &song.build());
        write(
            &format!("{index}.lrc"),
            format!("[00:00.10]{title}").as_bytes(),
        );
    }
    write("cover.png", PNG);
    write("rip.log", b"all good");
}

/// The smallest picture.
const PNG: &[u8] =
    b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\
    \x00\x00\x00\x01\x08\x00\x00\x00\x00\x3a\x7e\x9b\x55\x00\x00\x00\x0a\x49\x44\x41\
    \x54\x78\x9c\x63\x60\x00\x00\x00\x02\x00\x01\x48\xaf\xa4\x71\x00\x00\x00\x00\x49\
    \x45\x4e\x44\xae\x42\x60\x82";
