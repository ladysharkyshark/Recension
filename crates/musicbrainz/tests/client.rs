//! Asks a pretend MusicBrainz.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use recension_match::{Credits, Release};
use recension_musicbrainz::api::config::{Contact, RetryPolicy, Throttle, Timeouts, UserAgent};
use recension_musicbrainz::api::transport::{
    BlockingTransport, Headers, HttpRequest, RawResponse, TransportError, TransportErrorKind,
};
use recension_musicbrainz::api::{BlockingClient, ClientBuilder};
use recension_musicbrainz::{Cache, Client, Error, Found, Query};
use serde_json::{Value, json};

const GROUP: &str = "99999999-0000-4000-8000-000000000000";

/// Something that MusicBrainz could do.
enum Reply {
    Status(u16, Value),
    NoConnection,
    LostConnection,
    Nothing,
}

/// Does these things, one after the other.
#[derive(Default)]
struct FakeWeb {
    replies: Mutex<VecDeque<Reply>>,
    requests: Mutex<Vec<String>>,
}

impl BlockingTransport for FakeWeb {
    fn send(
        &self,
        request: HttpRequest,
        _: &Timeouts,
        _: usize,
    ) -> Result<RawResponse, TransportError> {
        self.requests.lock().unwrap().push(request.url);
        let reply = self.replies.lock().unwrap().pop_front();
        match reply.expect("one request too many") {
            Reply::Status(status, body) => Ok(RawResponse::new(
                status,
                Headers::new(),
                body.to_string().into_bytes(),
            )),
            Reply::NoConnection => Err(TransportError::new(TransportErrorKind::Connect, None)),
            Reply::LostConnection => Err(TransportError::new(TransportErrorKind::Io, None)),
            Reply::Nothing => {
                thread::sleep(Duration::from_secs(60));
                unreachable!("nobody waits this long")
            }
        }
    }
}

type Api = BlockingClient<Arc<FakeWeb>>;

fn web(replies: impl IntoIterator<Item = Reply>) -> (Arc<FakeWeb>, Api) {
    let web = Arc::new(FakeWeb {
        replies: Mutex::new(replies.into_iter().collect()),
        ..FakeWeb::default()
    });
    let user_agent = UserAgent::new("test", "0", Contact::url("https://example.com"));
    let api = ClientBuilder::blocking()
        .user_agent(user_agent.unwrap())
        .transport(Arc::clone(&web))
        // This never gets to the real one.
        .throttle(Throttle::disabled())
        .i_have_permission_to_exceed_rate_limit()
        .retry(RetryPolicy::default().with_backoff(Duration::ZERO, Duration::ZERO))
        .build();
    (web, api.unwrap())
}

fn client(api: Api, cancel: &AtomicBool) -> Client<'_, Arc<FakeWeb>> {
    Client {
        api,
        cache: Cache::in_memory().unwrap(),
        refresh: false,
        cancel,
    }
}

fn ok(body: Value) -> Reply {
    Reply::Status(200, body)
}

/// The ID of a release.
fn id(number: u8) -> String {
    format!("{number:08}-0000-4000-8000-000000000000")
}

/// One release like MusicBrainz describes it, with a few things that are
/// unusual.
fn souvlaki(number: u8) -> Value {
    json!({
        "id": id(number),
        "title": "Souvlaki",
        "disambiguation": "with \"Souvlaki Space Station\"",
        "status": "Official",
        "date": "1994-02-08",
        "country": "US",
        "barcode": "077778826323",
        "quality": "a new one",
        "packaging": "a new one",
        "something": "new",
        // Neither of these is known.
        "text-representation": {"language": "xyz", "script": "Xxxx"},
        "release-events": [
            {"date": "1994-02-08", "area": {
                "id": id(50), "name": "United States", "sort-name": "United States",
                "iso-3166-1-codes": ["US"],
            }},
            {"date": "", "area": {"id": id(51), "name": "Nowhere", "sort-name": "Nowhere"}},
            {"date": "1994-02-08", "area": null},
        ],
        "release-group": {"id": GROUP, "title": "Souvlaki", "primary-type": "Album",
            "secondary-types": ["Live"], "first-release-date": "1993-05-17"},
        "artist-credit": [
            {"name": "Slowdive", "joinphrase": " & ", "artist":
                {"id": id(52), "name": "Slowdive", "sort-name": "Slowdive"}},
            {"name": "Brian Eno", "joinphrase": "", "artist":
                {"id": id(53), "name": "Brian Eno", "sort-name": "Eno, Brian"}},
        ],
        "label-info": [
            {"catalog-number": "K2 88263", "label": {"id": id(54), "name": "SBK"}},
            {"catalog-number": null, "label": null},
        ],
        "media": [{
            "format": "Wax Roll",
            "title": "",
            "position": 1,
            "track-count": 2,
            "pregap": {
                "id": id(60), "position": 0, "number": "0", "title": "Hidden", "length": 1000,
            },
            "tracks": [
                {
                    "id": id(61),
                    "position": 1,
                    "number": "A1",
                    "title": "Alison",
                    "length": 231_893,
                    "artist-credit": [{"name": "Slowdive", "joinphrase": "", "artist":
                        {"id": id(52), "name": "Slowdive", "sort-name": "Slowdive"}}],
                    "recording": {"id": id(71), "title": "x", "isrcs": ["GBAYE9300082"]},
                },
                {
                    "id": id(62),
                    "position": 2,
                    "number": "A2",
                    "title": "Machine Gun",
                    "length": null,
                    "recording": {"id": id(72), "title": "y"},
                },
            ],
        }],
    })
}

fn page(numbers: &[u8], total: usize) -> Reply {
    let releases: Vec<_> = numbers.iter().map(|&number| souvlaki(number)).collect();
    ok(json!({"release-count": total, "release-offset": 0, "releases": releases}))
}

#[test]
fn reads_a_release() {
    let cancel = AtomicBool::new(false);
    let (_, api) = web([ok(souvlaki(1))]);
    let release = client(api, &cancel).release(id(1).parse().unwrap());
    let expected: Release = serde_json::from_value(json!({
        "id": id(1),
        "group": GROUP,
        "title": "Souvlaki",
        "comment": "with \"Souvlaki Space Station\"",
        "artist": "Slowdive & Brian Eno",
        "artist_sort": "Slowdive & Eno, Brian",
        "artists": [
            {"id": id(52), "name": "Slowdive"},
            {"id": id(53), "name": "Brian Eno"},
        ],
        "is_official": true,
        "status": "Official",
        "types": ["Album", "Live"],
        "first_date": "1993-05-17",
        "script": "Xxxx",
        "date": "1994-02-08",
        "countries": ["US"],
        "barcode": "077778826323",
        "labels": [
            {"name": "SBK", "catalog_number": "K2 88263"},
            {"name": null, "catalog_number": null},
        ],
        "discs": [{
            "format": "Wax Roll",
            "title": "",
            "tracks": [
                {
                    "id": id(61),
                    "recording": id(71),
                    "position": 1,
                    "title": "Alison",
                    "artist": "Slowdive",
                    "artist_sort": "Slowdive",
                    "artists": [{"id": id(52), "name": "Slowdive"}],
                    "length": {"secs": 231, "nanos": 893_000_000},
                    "isrcs": ["GBAYE9300082"],
                },
                {
                    "id": id(62),
                    "recording": id(72),
                    "position": 2,
                    "title": "Machine Gun",
                    "artist": "",
                    "length": null,
                    "isrcs": [],
                },
            ],
        }],
    }))
    .unwrap();
    assert_eq!(release.unwrap().unwrap(), expected);
}

#[test]
fn reads_credits() {
    let artist = |number, name: &str, sort_name: &str| json!({"id": id(number), "name": name, "sort-name": sort_name});
    let genre = |name: &str, count| json!({"id": id(90), "name": name, "count": count});
    let eno = artist(53, "Brian Eno", "Eno, Brian");
    let mut release = souvlaki(1);
    release["genres"] = json!([genre("shoegaze", 1)]);
    release["release-group"]["genres"] = json!([genre("dream pop", 2)]);
    release["artist-credit"][0]["artist"]["genres"] = json!([genre("rock", 3)]);
    release["relations"] = json!([
        {"type": "producer", "target-type": "artist", "direction": "backward",
            "attributes": [], "target-credit": "", "artist": eno},
        {"type": "license", "target-type": "url", "direction": "forward", "attributes": [],
            "url": {"id": id(80), "resource": "https://example.com/license"}},
        {"type": "discogs", "target-type": "url", "direction": "forward", "attributes": [],
            "url": {"id": id(81), "resource": "https://example.com/discogs"}},
    ]);
    let recording = &mut release["media"][0]["tracks"][0]["recording"];
    recording["genres"] = json!([genre("rock", -1)]);
    recording["relations"] = json!([
        {"type": "instrument", "target-type": "artist", "direction": "backward",
            "attributes": ["guest", "synthesizer"],
            "attribute-credits": {"synthesizer": "Minimoog"},
            "target-credit": "Eno", "artist": eno},
        {"type": "performance", "target-type": "work", "direction": "forward",
            "attributes": ["cover", "instrumental"], "work": {
                "id": id(82), "title": "Alison", "languages": ["eng"], "relations": [
                    {"type": "composer", "target-type": "artist", "direction": "backward",
                        "attributes": [], "artist": eno},
                ],
            }},
    ]);
    let expected: Credits = serde_json::from_value(json!({
        "release": {
            "genres": [{"name": "shoegaze", "votes": 1}, {"name": "dream pop", "votes": 2}],
            "people": [{"name": "Brian Eno", "sort_name": "Eno, Brian", "role": "producer",
                "details": []}],
            "works": [],
            "licenses": ["https://example.com/license"],
        },
        "artist_genres": [{"name": "rock", "votes": 3}],
        "tracks": {
            id(61): {
                "genres": [{"name": "rock", "votes": -1}],
                "people": [{"name": "Eno", "sort_name": "Eno, Brian", "role": "instrument",
                    "details": ["guest", "Minimoog"]}],
                "works": [{"id": id(82), "title": "Alison", "languages": ["eng"],
                    "is_instrumental": true, "people": [{"name": "Brian Eno",
                        "sort_name": "Eno, Brian", "role": "composer", "details": []}]}],
                "licenses": [],
            },
            id(62): {"genres": [], "people": [], "works": [], "licenses": []},
        },
    }))
    .unwrap();
    let cancel = AtomicBool::new(false);
    let (web, api) = web([ok(release)]);
    let client = client(api, &cancel);
    let ask = || client.credits(id(1).parse().unwrap()).unwrap().unwrap();
    assert_eq!(ask(), expected);
    // The second time, it's saved.
    assert_eq!(ask(), expected);
    let request = web.requests.lock().unwrap().concat();
    for wanted in [
        "genres",
        "artist-rels",
        "recording-level-rels",
        "work-level-rels",
    ] {
        assert!(request.contains(wanted), "{request}");
    }
}

#[test]
fn reads_all_pages() {
    let cancel = AtomicBool::new(false);
    let (web, api) = web([page(&[1, 2], 5), page(&[3], 5), page(&[4, 5], 5)]);
    let releases = client(api, &cancel).editions(GROUP.parse().unwrap());
    let ids: Vec<_> = releases
        .unwrap()
        .into_iter()
        .map(|release| release.id)
        .collect();
    assert_eq!(ids, [1, 2, 3, 4, 5].map(id));
    let requests = web.requests.lock().unwrap();
    assert!(!requests[0].contains("offset="));
    assert!(requests[1].contains("offset=2"));
    assert!(requests[2].contains("offset=3"));
}

/// Someone may delete a release between two pages.
#[test]
fn stops_at_an_empty_page() {
    let cancel = AtomicBool::new(false);
    let (_, api) = web([page(&[1], 2), page(&[], 2)]);
    let releases = client(api, &cancel).editions(GROUP.parse().unwrap());
    assert_eq!(releases.unwrap().len(), 1);
}

#[test]
fn searches_for_names_with_special_characters() {
    let cancel = AtomicBool::new(false);
    let (web, api) = web([ok(json!({"count": 1, "offset": 0, "releases": [{
        "id": id(1),
        "score": 100,
        "title": "Beats, Rhymes & Life",
        "artist-credit": [{"name": "A Tribe Called Quest", "artist":
            {"id": id(2), "name": "A Tribe Called Quest", "sort-name": "Tribe"}}],
        "release-group": {"id": GROUP, "title": "Beats, Rhymes & Life"},
        "track-count": 3,
        "media": [{"track-count": 2}, {"track-count": 1}],
    }]}))]);
    let query = Query::Album {
        title: "Beats, Rhymes & Life + \"1\"".to_owned(),
        artist: Some("A Tribe Called Quest".to_owned()),
        tracks: None,
        loose: false,
    };
    assert_eq!(
        client(api, &cancel).search(&query).unwrap(),
        [Found {
            id: id(1),
            group: GROUP.to_owned(),
            title: "Beats, Rhymes & Life".to_owned(),
            artist: "A Tribe Called Quest".to_owned(),
            tracks: 3,
        }]
    );
    let url = &web.requests.lock().unwrap()[0];
    let escaped = "%22Beats%2C%20Rhymes%20%26%20Life%20%2B%20%5C%221%5C%22%22";
    let comma = escaped.replace("%2C", ",");
    assert!(url.contains(escaped) || url.contains(&comma), "{url}");
}

#[test]
fn searches_by_length() {
    let cancel = AtomicBool::new(false);
    let (web, api) = web([page(&[1], 1)]);
    let client = client(api, &cancel);
    let lengths = [Duration::from_secs(2), Duration::from_secs(4)];
    assert_eq!(client.search_lengths(&lengths).unwrap()[0].id, id(1));
    let url = &web.requests.lock().unwrap()[0];
    assert!(url.contains("toc=1%202%20600%20150%20300"), "{url}");
    // There's nothing to ask.
    assert_eq!(client.search_lengths(&[]).unwrap(), []);
}

/// "Busy" isn't the same as "nothing found", and asking again has to work.
#[test]
fn does_not_remember_problems() {
    let cancel = AtomicBool::new(false);
    let busy = || Reply::Status(503, json!({"error": "busy"}));
    let offline = || Reply::NoConnection;
    let replies = [busy(), busy(), busy(), offline(), offline(), offline()];
    let strange = [ok(json!({"error": "?"})), ok(json!("hello"))];
    let (_, api) = web(replies.into_iter().chain(strange).chain([ok(souvlaki(1))]));
    let client = client(api, &cancel);
    let ask = || client.release(id(1).parse().unwrap());
    assert!(matches!(ask(), Err(Error::Busy)));
    assert!(matches!(ask(), Err(Error::Failed(_))));
    assert!(matches!(ask(), Err(Error::Unexpected(_))));
    assert!(matches!(ask(), Err(Error::Unexpected(_))));
    assert!(ask().unwrap().is_some());
}

#[test]
fn tries_again_when_the_connection_is_lost() {
    let cancel = AtomicBool::new(false);
    let lost = || Reply::LostConnection;
    let (_, api) = web([lost(), lost(), ok(souvlaki(1)), lost(), lost(), lost()]);
    let client = client(api, &cancel);
    let ask = |number| client.release(id(number).parse().unwrap());
    assert!(ask(1).unwrap().is_some());
    assert!(matches!(ask(2), Err(Error::Failed(_))));
}

#[test]
fn can_be_stopped_while_waiting() {
    let cancel = AtomicBool::new(false);
    let (_, api) = web([Reply::Nothing]);
    let client = client(api, &cancel);
    let start = Instant::now();
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(50));
            cancel.store(true, Ordering::Relaxed);
        });
        let result = client.release(id(1).parse().unwrap());
        assert!(matches!(result, Err(Error::Cancelled)));
    });
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn remembers_answers() {
    let cancel = AtomicBool::new(false);
    let gone = || Reply::Status(404, json!({"error": "Not Found"}));
    let (web, api) = web([ok(souvlaki(1)), gone(), gone()]);
    let mut client = client(api, &cancel);
    let ask = |client: &Client<'_, _>, number| client.release(id(number).parse().unwrap()).unwrap();
    for _ in 0..2 {
        assert_eq!(ask(&client, 1).unwrap().id, id(1));
        assert_eq!(ask(&client, 2), None);
    }
    assert_eq!(web.requests.lock().unwrap().len(), 2);

    client.refresh = true;
    assert_eq!(ask(&client, 1), None);
    client.refresh = false;
    assert_eq!(ask(&client, 1), None);
}
