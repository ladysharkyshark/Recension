//! Uses a pretend MusicBrainz, which knows two albums.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use recension_core::tags::{Entry, Tags};
use recension_core::track::{Audio, Codec, Track};
use recension_musicbrainz::api::ClientBuilder;
use recension_musicbrainz::api::config::{Contact, RetryPolicy, Throttle, Timeouts, UserAgent};
use recension_musicbrainz::api::transport::{Headers, HttpRequest, RawResponse, TransportError};
use serde_json::{Value, json};

use super::*;

pub(crate) const SOUVLAKI: &str = "aaaaaaaa-0000-4000-8000-000000000000";
pub(crate) const SOUVLAKI_US: &str = "aaaaaaaa-0000-4000-8000-000000000001";
pub(crate) const SOUVLAKI_JP: &str = "aaaaaaaa-0000-4000-8000-000000000002";
/// It became part of the Japanese one.
const SOUVLAKI_MERGED: &str = "aaaaaaaa-0000-4000-8000-000000000003";
/// Something else with the same title.
const COOKING: &str = "bbbbbbbb-0000-4000-8000-000000000000";
const COOKING_CD: &str = "bbbbbbbb-0000-4000-8000-000000000001";
const GONE: &str = "cccccccc-0000-4000-8000-000000000000";

pub(crate) const SONGS: [&str; 3] = ["Alison", "Machine Gun", "40 Days"];

/// Answers with the first of these whose text is in the URL. Without one, there's
/// nothing to be found.
pub(crate) struct FakeWeb {
    pub(crate) special: Vec<(&'static str, RawResponse)>,
    pub(crate) requests: Mutex<Vec<String>>,
    /// How long every song is, in milliseconds.
    pub(crate) length: u32,
}

impl BlockingTransport for FakeWeb {
    fn send(
        &self,
        request: HttpRequest,
        _: &Timeouts,
        _: usize,
    ) -> Result<RawResponse, TransportError> {
        let url = &request.url;
        self.requests.lock().unwrap().push(url.clone());
        if let Some((_, reply)) = self.special.iter().find(|(part, _)| url.contains(part)) {
            return Ok(reply.clone());
        }
        let release = |id, group, artist, country, songs| {
            release(id, group, artist, country, songs, self.length)
        };
        let us = release(SOUVLAKI_US, SOUVLAKI, "Slowdive", "US", &SONGS);
        let jp = release(SOUVLAKI_JP, SOUVLAKI, "Slowdive", "JP", &SONGS);
        let cooking = release(COOKING_CD, COOKING, "Chefs", "GR", &["Pork", "Pita"]);
        let is = |part: &str| url.contains(part);
        let one = [
            (SOUVLAKI_US, &us),
            (SOUVLAKI_JP, &jp),
            (SOUVLAKI_MERGED, &jp),
            (COOKING_CD, &cooking),
        ];
        if is("/release/") {
            let known = one.iter().find(|(id, _)| is(id));
            return Ok(known.map_or(status(404), |(_, release)| ok(release)));
        }
        let releases = if is(&format!("release-group={SOUVLAKI}")) || is("Slowdive") {
            vec![us, jp]
        } else if is(COOKING) {
            vec![cooking]
        } else if is("Souvlaki") {
            // The wrong one comes first.
            vec![cooking, us]
        } else {
            vec![]
        };
        Ok(ok(&json!({
            "release-count": releases.len(),
            "count": releases.len(),
            "offset": 0,
            "releases": releases,
        })))
    }
}

pub(crate) fn status(status: u16) -> RawResponse {
    RawResponse::new(status, Headers::new(), b"{}".to_vec())
}

fn ok(body: &Value) -> RawResponse {
    RawResponse::new(200, Headers::new(), body.to_string().into_bytes())
}

fn release(
    id: &str,
    group: &str,
    artist: &str,
    country: &str,
    songs: &[&str],
    length: u32,
) -> Value {
    let tracks = songs.iter().enumerate().map(|(position, title)| {
        json!({
            "id": format!("{position:08}-0000-4000-8000-000000000000"),
            "number": (position + 1).to_string(),
            "position": position + 1,
            "title": title,
            "length": length,
        })
    });
    json!({
        "id": id,
        "title": "Souvlaki",
        "status": "Official",
        "country": country,
        "date": "1993",
        "release-group": {
            "id": group, "title": "Souvlaki", "first-release-date": "1993",
        },
        "artist-credit": [{"name": artist, "artist": {
            "id": GONE, "name": artist, "sort-name": artist,
        }}],
        "media": [{
            "format": "CD",
            "track-count": songs.len(),
            "tracks": tracks.collect::<Value>(),
        }],
    })
}

/// A library with one album per folder.
fn library(albums: &[(&str, &[(&str, &str)])]) -> Library {
    let mut tracks = Vec::new();
    for (folder, tags) in albums {
        for (position, title) in SONGS.iter().enumerate() {
            let number = (position + 1).to_string();
            let own = [("TITLE", *title), ("TRACKNUMBER", &number)];
            let entries = own.iter().chain(*tags).map(|(name, value)| Entry::Field {
                name: (*name).into(),
                value: (*value).to_owned(),
            });
            tracks.push(Track {
                path: format!("{folder}/{number}.flac").into(),
                audio: Audio {
                    codec: Codec::Flac,
                    sample_rate: 44_100,
                    bit_depth: Some(16),
                    channels: 2,
                    duration: Duration::from_secs(200),
                    md5: None,
                    has_picture: false,
                    has_stray_id3: false,
                },
                tags: entries.collect::<Tags>(),
            });
        }
    }
    Library::new(tracks, Vec::new(), Vec::new())
}

const NAMES: &[(&str, &str)] = &[("ALBUM", "Souvlaki"), ("ARTIST", "Slowdive")];

/// A client with an index, for one test.
struct Setup {
    index: Index,
    cancel: AtomicBool,
    web: Arc<FakeWeb>,
    preferences: Preferences,
}

pub(crate) fn client<'a>(web: &Arc<FakeWeb>, cancel: &'a AtomicBool) -> Client<'a, Arc<FakeWeb>> {
    let user_agent = UserAgent::new("test", "0", Contact::url("https://example.com"));
    let api = ClientBuilder::blocking()
        .user_agent(user_agent.unwrap())
        .transport(Arc::clone(web))
        // This never gets to the real one.
        .throttle(Throttle::disabled())
        .i_have_permission_to_exceed_rate_limit()
        .retry(RetryPolicy::default().with_backoff(Duration::ZERO, Duration::ZERO))
        .build();
    Client {
        api: api.unwrap(),
        cache: Cache::in_memory().unwrap(),
        refresh: false,
        cancel,
    }
}

impl Setup {
    fn new(special: Vec<(&'static str, RawResponse)>) -> Self {
        Self {
            index: Index::in_memory().unwrap(),
            cancel: AtomicBool::new(false),
            web: Arc::new(FakeWeb {
                special,
                requests: Mutex::default(),
                length: 200_000,
            }),
            preferences: Preferences::default(),
        }
    }

    fn client(&self) -> Client<'_, Arc<FakeWeb>> {
        client(&self.web, &self.cancel)
    }

    fn match_missing(&self, library: &Library, again: bool) -> Result<Summary, crate::Error> {
        let client = self.client();
        match_missing(
            &client,
            &self.index,
            library,
            &self.preferences,
            again,
            |_| {},
        )
    }

    fn match_album(&self, library: &Library, album: usize) -> Matched {
        let album = Known::new(library, album);
        match_album(&self.client(), &self.index, album, &self.preferences).unwrap()
    }

    fn choose(&self, library: &Library, album: usize, link: &str) -> Result<Matched, crate::Error> {
        choose_release(
            &self.client(),
            &self.index,
            Known::new(library, album),
            &Link::parse(link).unwrap(),
            &self.preferences,
        )
    }

    fn find(&self, tags: &[(&str, &str)]) -> Matches {
        let album = Known::new(&library(&[("a", tags)]), 0);
        find(&self.client(), &album.files, &self.preferences).unwrap()
    }

    fn picks(&self, library: &Library) -> HashMap<usize, Pick> {
        picks(&self.index, library).unwrap()
    }
}

/// The ID of the pick, if there is one.
fn best(matches: &Matches) -> Option<&str> {
    let best = matches.candidates.first()?;
    (matches.verdict != Verdict::NoMatch).then_some(&best.release.id)
}

fn picked(pick: &Pick) -> Option<&str> {
    pick.release.as_ref().map(|release| release.id.as_str())
}

#[test]
fn finds_albums_without_an_id_and_remembers_them() {
    let setup = Setup::new(Vec::new());
    let library = library(&[
        ("1", NAMES),
        ("2", &[("ALBUM", "Unknown"), ("ARTIST", "Nobody")]),
        ("3", &[("ALBUM", "Has one"), ("MUSICBRAINZ_ALBUMID", GONE)]),
    ]);
    let position = |title: &str| {
        let mut albums = library.albums().iter();
        albums
            .position(|album| album.title.as_deref() == Some(title))
            .unwrap()
    };
    let summary = setup.match_missing(&library, false).unwrap();
    assert_eq!(summary.searched, 2);
    let picks = setup.picks(&library);
    assert_eq!(picks.len(), 2);
    let souvlaki = &picks[&position("Souvlaki")];
    assert_eq!(picked(souvlaki), Some(SOUVLAKI_US));
    // Nothing but the country distinguishes them.
    assert_eq!(souvlaki.verdict, Verdict::Check(Doubt::Close(2)));
    assert!(!souvlaki.is_chosen);
    assert_eq!(picked(&picks[&position("Unknown")]), None);

    // The next time, it only looks for what's still missing.
    assert_eq!(setup.match_missing(&library, false).unwrap().searched, 1);
    assert_eq!(setup.match_missing(&library, true).unwrap().searched, 2);
}

#[test]
fn searches_until_it_fits() {
    let setup = Setup::new(Vec::new());
    // Without an artist, the first result is the wrong album.
    let matches = setup.find(&[("ALBUM", "Souvlaki")]);
    assert_eq!(best(&matches), Some(SOUVLAKI_US));
    // A wrong barcode finds nothing.
    let matches = setup.find(&[NAMES, &[("BARCODE", "123")]].concat());
    assert_eq!(best(&matches), Some(SOUVLAKI_US));
    let first = &setup.web.requests.lock().unwrap()[..];
    assert!(first.iter().any(|url| url.contains("barcode")));
}

#[test]
fn finds_albums_by_length_if_they_have_no_tags() {
    let answer = json!({"release-count": 1, "releases": [{
        "id": SOUVLAKI_JP,
        "title": "Souvlaki",
        "release-group": {"id": SOUVLAKI, "title": "Souvlaki"},
        "media": [{"track-count": 3}],
    }]});
    let setup = Setup::new(vec![(
        "toc=1%203%2045150%20150%2015150%2030150",
        ok(&answer),
    )]);
    assert_eq!(best(&setup.find(&[])), Some(SOUVLAKI_US));
}

#[test]
fn an_id_in_the_files_wins() {
    let setup = Setup::new(Vec::new());
    let with_id = |id| setup.find(&[NAMES, &[("MUSICBRAINZ_ALBUMID", id)]].concat());
    let matches = with_id(SOUVLAKI_JP);
    assert_eq!(best(&matches), Some(SOUVLAKI_JP));
    assert_eq!(matches.verdict, Verdict::Kept(None));
    assert_eq!(matches.candidates.len(), 2);
    assert_eq!(best(&with_id(SOUVLAKI_MERGED)), Some(SOUVLAKI_JP));
    // This one doesn't fit, but that's no reason to replace it.
    let matches = with_id(COOKING_CD);
    assert_eq!(best(&matches), Some(COOKING_CD));
    assert!(matches!(matches.verdict, Verdict::Kept(Some(_))));
    // These don't exist, so it searches instead.
    assert_eq!(best(&with_id(GONE)), Some(SOUVLAKI_US));
    assert_eq!(best(&with_id("nonsense")), Some(SOUVLAKI_US));
    let requests = setup.web.requests.lock().unwrap();
    assert!(!requests.iter().any(|url| url.contains("nonsense")));
}

#[test]
fn a_choice_stays() {
    let setup = Setup::new(Vec::new());
    let library = library(&[("1", NAMES)]);
    setup.match_missing(&library, false).unwrap();
    let url = format!("https://musicbrainz.org/release/{SOUVLAKI_JP}");
    let matched = setup.choose(&library, 0, &url).unwrap();
    assert!(matched.is_chosen);
    assert_eq!(best(&matched.matches), Some(SOUVLAKI_JP));

    assert_eq!(setup.match_missing(&library, true).unwrap().searched, 0);
    let matched = setup.match_album(&library, 0);
    assert!(matched.is_chosen);
    assert_eq!(best(&matched.matches), Some(SOUVLAKI_JP));
    let pick = &setup.picks(&library)[&0];
    assert!(pick.is_chosen);
    assert_eq!(picked(pick), Some(SOUVLAKI_JP));

    let key = key(&library.albums()[0]);
    setup.index.forget_pick(&key).unwrap();
    assert!(setup.picks(&library).is_empty());
    let matched = setup.match_album(&library, 0);
    assert!(!matched.is_chosen);
    assert_eq!(picked(&setup.picks(&library)[&0]), Some(SOUVLAKI_US));
}

#[test]
fn can_choose_an_album_and_leave_the_edition_open() {
    let setup = Setup::new(Vec::new());
    let library = library(&[(
        "1",
        &[NAMES, &[("MUSICBRAINZ_ALBUMID", COOKING_CD)]].concat(),
    )]);
    let url = format!("https://musicbrainz.org/release-group/{SOUVLAKI}");
    let matched = setup.choose(&library, 0, &url).unwrap();
    assert_eq!(best(&matched.matches), Some(SOUVLAKI_US));
    assert_eq!(picked(&setup.picks(&library)[&0]), Some(SOUVLAKI_US));
}

#[test]
fn a_bad_link_changes_nothing() {
    let setup = Setup::new(Vec::new());
    let library = library(&[("1", NAMES)]);
    for link in [
        GONE.to_owned(),
        format!("https://musicbrainz.org/release-group/{GONE}"),
    ] {
        let error = setup.choose(&library, 0, &link).unwrap_err();
        assert!(matches!(
            error,
            crate::Error::Matching(Error::NoSuchRelease)
        ));
    }
    assert!(setup.picks(&library).is_empty());
}

#[test]
fn keeps_what_it_found_before_a_problem() {
    let setup = Setup::new(vec![("Second", status(503))]);
    let library = library(&[
        ("1", NAMES),
        ("2", &[("ALBUM", "Second"), ("ARTIST", "Someone")]),
    ]);
    let error = setup.match_missing(&library, false).unwrap_err();
    assert!(error.to_string().contains("busy"), "{error}");
    // The second one isn't there, not even as "nothing found".
    let picks: Vec<_> = setup.picks(&library).into_values().collect();
    assert_eq!(
        picks.iter().map(picked).collect::<Vec<_>>(),
        [Some(SOUVLAKI_US)]
    );
}

#[test]
fn continues_after_a_strange_answer() {
    let setup = Setup::new(vec![("First", ok(&json!("?")))]);
    let library = library(&[
        ("1", &[("ALBUM", "First"), ("ARTIST", "Artist")]),
        ("2", NAMES),
    ]);
    let summary = setup.match_missing(&library, false).unwrap();
    assert_eq!(summary.searched, 1);
    assert_eq!(summary.failures[0].0, "First");
}

#[test]
fn stops_when_asked() {
    let setup = Setup::new(Vec::new());
    setup.cancel.store(true, Ordering::Relaxed);
    let library = library(&[("1", NAMES)]);
    let summary = setup.match_missing(&library, false).unwrap();
    assert!(summary.cancelled);
    assert!(setup.picks(&library).is_empty());
}

#[test]
fn forgets_guesses_when_the_album_changes() {
    let setup = Setup::new(Vec::new());
    let before = library(&[("1", NAMES)]);
    setup.match_missing(&before, false).unwrap();
    let mut tracks = before.tracks().iter().map(|track| track.track.clone());
    tracks.next();
    let after = Library::new(tracks.collect(), Vec::new(), Vec::new());
    assert!(setup.picks(&after).is_empty());
    assert_eq!(setup.match_missing(&after, false).unwrap().searched, 1);
    assert_eq!(setup.picks(&after)[&0].verdict, Verdict::Confirm);

    setup.choose(&after, 0, SOUVLAKI_JP).unwrap();
    assert_eq!(picked(&setup.picks(&before)[&0]), Some(SOUVLAKI_JP));
}

#[test]
fn remembers_a_release_without_asking_again() {
    let setup = Setup::new(Vec::new());
    let library = library(&[("1", NAMES)]);
    let found = setup.match_album(&library, 0);
    let other = found.matches.candidates[1].release.clone();
    let requests = setup.web.requests.lock().unwrap().len();
    let album = Known::new(&library, 0);
    keep_release(&setup.index, album, other, &setup.preferences).unwrap();
    assert_eq!(setup.web.requests.lock().unwrap().len(), requests);
    let pick = &setup.picks(&library)[&0];
    assert_eq!(picked(pick), Some(SOUVLAKI_JP));
    assert!(pick.is_chosen);
    assert_eq!(pick.verdict, Verdict::Kept(None));
}

#[test]
fn looks_up_text_and_links_without_remembering() {
    let setup = Setup::new(Vec::new());
    let tags = [NAMES, &[("MUSICBRAINZ_ALBUMID", COOKING_CD)]].concat();
    let library = library(&[("1", &tags)]);
    let look_up = |text: &str| {
        let album = Known::new(&library, 0);
        look_up(&setup.client(), album, text, &setup.preferences)
    };
    let first = |text: &str| {
        let matches = look_up(text).unwrap().matches;
        matches.candidates[0].release.id.clone()
    };
    // The ID in the files isn't what they're looking for.
    assert_eq!(first("slowdive Souvlaki"), SOUVLAKI_US);
    assert_eq!(first(SOUVLAKI_JP), SOUVLAKI_JP);
    let group = format!("https://musicbrainz.org/release-group/{SOUVLAKI}");
    assert_eq!(first(&group), SOUVLAKI_US);
    assert!(matches!(look_up(GONE), Err(Error::NoSuchRelease)));
    let nothing = look_up("something else").unwrap().matches;
    assert_eq!(nothing.verdict, Verdict::NoMatch);
    assert!(setup.picks(&library).is_empty());
}
