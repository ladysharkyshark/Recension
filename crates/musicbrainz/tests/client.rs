//! Asks a pretend MusicBrainz, in no time.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use recension_match::Release;
use recension_musicbrainz::{
    Cache, Client, Clock, Error, Found, Pace, Query, Reply, Web, WebError,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const HOUR: Duration = Duration::from_secs(60 * 60);

/// A clock that only moves when someone waits.
struct FakeClock<'a> {
    now: Cell<SystemTime>,
    /// Asks to stop at this time.
    stop: Option<(SystemTime, &'a AtomicBool)>,
}

impl Clock for &FakeClock<'_> {
    fn now(&self) -> SystemTime {
        self.now.get()
    }

    fn sleep(&self, time: Duration) {
        self.now.set(self.now.get() + time);
        if let Some((at, cancel)) = self.stop
            && self.now.get() >= at
        {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// Gives these replies, one after the other.
struct FakeWeb<'a> {
    replies: RefCell<VecDeque<Result<Reply, WebError>>>,
    /// The requests so far, and when they came.
    requests: RefCell<Vec<(SystemTime, String)>>,
    clock: &'a FakeClock<'a>,
}

impl Web for &FakeWeb<'_> {
    fn get(&self, url: &str) -> Result<Reply, WebError> {
        let now = self.clock.now.get();
        self.requests.borrow_mut().push((now, url.to_owned()));
        let mut replies = self.replies.borrow_mut();
        replies.pop_front().expect("one request too many")
    }
}

/// Everything a test needs.
struct Setup {
    folder: TempDir,
    cancel: AtomicBool,
    start: SystemTime,
}

impl Setup {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().unwrap(),
            cancel: AtomicBool::new(false),
            // The cache deletes what's old by the real time. The rest is easier
            // to compare without fractions of a second.
            start: UNIX_EPOCH + Duration::from_secs(UNIX_EPOCH.elapsed().unwrap().as_secs()),
        }
    }

    fn clock(&self) -> FakeClock<'_> {
        FakeClock {
            now: Cell::new(self.start),
            stop: None,
        }
    }

    fn client<'a, 'w>(
        &'a self,
        web: &'w FakeWeb<'w>,
    ) -> Client<'a, &'w FakeWeb<'w>, &'w FakeClock<'w>> {
        Client {
            web,
            clock: web.clock,
            pace: Pace::new(self.folder.path().join("new folder/pace")),
            cache: Cache::open(&self.folder.path().join("answers")).unwrap(),
            refresh: false,
            cancel: &self.cancel,
        }
    }
}

fn web<'a>(
    clock: &'a FakeClock<'a>,
    replies: impl IntoIterator<Item = Result<Reply, WebError>>,
) -> FakeWeb<'a> {
    FakeWeb {
        replies: RefCell::new(replies.into_iter().collect()),
        requests: RefCell::default(),
        clock,
    }
}

#[expect(clippy::unnecessary_wraps, reason = "it's one of the replies")]
fn ok(body: &Value) -> Result<Reply, WebError> {
    Ok(Reply {
        status: 200,
        retry_after: None,
        body: body.to_string().into_bytes(),
    })
}

#[expect(clippy::unnecessary_wraps, reason = "it's one of the replies")]
fn status(status: u16, retry_after: Option<u64>) -> Result<Reply, WebError> {
    Ok(Reply {
        status,
        retry_after: retry_after.map(Duration::from_secs),
        body: br#"{"error": "something"}"#.to_vec(),
    })
}

fn lost() -> Result<Reply, WebError> {
    Err(WebError("connection reset".to_owned()))
}

/// One release like MusicBrainz describes it, with a few things that are
/// unusual.
fn souvlaki(id: &str) -> Value {
    json!({
        "id": id,
        "title": "Souvlaki",
        "disambiguation": "with \"Souvlaki Space Station\"",
        "status": "Official",
        "date": "1994-02-08",
        "country": "US",
        "barcode": "077778826323",
        "quality": "a new one",
        "text-representation": {"language": "xyz", "script": "Xxxx"},
        "release-events": [
            {"date": "1994-02-08", "area": {"name": "United States", "iso-3166-1-codes": ["US"]}},
            {"date": "", "area": {"name": "Nowhere"}},
            {"date": "1994-02-08", "area": null},
        ],
        "release-group": {"id": "group", "primary-type": null},
        "artist-credit": [
            {"name": "Slowdive", "joinphrase": " & "},
            {"name": "Brian Eno", "joinphrase": ""},
        ],
        "label-info": [
            {"catalog-number": "K2 88263", "label": {"name": "SBK"}},
            {"catalog-number": null, "label": null},
        ],
        "media": [{
            "format": "CD",
            "title": "",
            "position": 1,
            "track-count": 2,
            "pregap": {"id": "hidden", "position": 0, "title": "Hidden", "length": 1000},
            "tracks": [
                {
                    "id": "t1",
                    "position": 1,
                    "number": "A1",
                    "title": "Alison",
                    "length": 231_893,
                    "artist-credit": [{"name": "Slowdive", "joinphrase": ""}],
                    "recording": {"id": "r1", "isrcs": ["GBAYE9300082"]},
                },
                {
                    "id": "t2",
                    "position": 2,
                    "number": "A2",
                    "title": "Machine Gun",
                    "length": null,
                    "recording": {"id": "r2"},
                },
            ],
        }],
    })
}

fn page(ids: &[&str], total: usize) -> Value {
    let releases: Vec<_> = ids.iter().map(|id| souvlaki(id)).collect();
    json!({"release-count": total, "release-offset": 0, "releases": releases})
}

#[test]
fn reads_a_release() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(&clock, [ok(&souvlaki("one"))]);
    let release = setup.client(&web).release("one").unwrap().unwrap();
    let expected: Release = serde_json::from_value(json!({
        "id": "one",
        "group": "group",
        "title": "Souvlaki",
        "comment": "with \"Souvlaki Space Station\"",
        "artist": "Slowdive & Brian Eno",
        "is_official": true,
        "date": "1994-02-08",
        "countries": ["US"],
        "barcode": "077778826323",
        "labels": [
            {"name": "SBK", "catalog_number": "K2 88263"},
            {"name": null, "catalog_number": null},
        ],
        "discs": [{
            "format": "CD",
            "title": "",
            "tracks": [
                {
                    "id": "t1",
                    "recording": "r1",
                    "position": 1,
                    "title": "Alison",
                    "artist": "Slowdive",
                    "length": {"secs": 231, "nanos": 893_000_000},
                    "isrcs": ["GBAYE9300082"],
                },
                {
                    "id": "t2",
                    "recording": "r2",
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
    assert_eq!(release, expected);
}

#[test]
fn reads_all_pages() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(
        &clock,
        [
            ok(&page(&["a", "b"], 5)),
            ok(&page(&["c"], 5)),
            ok(&page(&["d", "e"], 5)),
        ],
    );
    let releases = setup.client(&web).editions("group").unwrap();
    let ids: Vec<_> = releases.iter().map(|release| &release.id).collect();
    assert_eq!(ids, ["a", "b", "c", "d", "e"]);
    let requests = web.requests.borrow();
    let offsets = requests.iter().map(|(_, url)| {
        let (_, offset) = url.split_once("&offset=").unwrap();
        offset.split('&').next().unwrap()
    });
    assert_eq!(offsets.collect::<Vec<_>>(), ["0", "2", "3"]);
}

/// Someone may delete a release between two pages.
#[test]
fn stops_at_an_empty_page() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(&clock, [ok(&page(&["a"], 2)), ok(&page(&[], 2))]);
    assert_eq!(setup.client(&web).editions("group").unwrap().len(), 1);
}

#[test]
fn searches_for_names_with_special_characters() {
    let setup = Setup::new();
    let clock = setup.clock();
    let answer = json!({"count": 1, "offset": 0, "releases": [{
        "id": "one",
        "score": 100,
        "title": "Beats, Rhymes & Life",
        "artist-credit": [{"name": "A Tribe Called Quest"}],
        "release-group": {"id": "group"},
        "track-count": 3,
        "media": [{"track-count": 2}, {"track-count": 1}],
    }]});
    let web = web(&clock, [ok(&answer)]);
    let query = Query::Album {
        title: "Beats, Rhymes & Life".to_owned(),
        artist: Some("A Tribe Called Quest".to_owned()),
        tracks: None,
        loose: false,
    };
    let found = setup.client(&web).search(&query).unwrap();
    assert_eq!(
        found,
        [Found {
            id: "one".to_owned(),
            group: "group".to_owned(),
            title: "Beats, Rhymes & Life".to_owned(),
            artist: "A Tribe Called Quest".to_owned(),
            tracks: 3,
        }]
    );
    assert_eq!(
        web.requests.borrow()[0].1,
        "https://musicbrainz.org/ws/2/release?limit=25&query=release%3A%22Beats%2C%20Rhymes%20%26%20Life%22%20AND%20artist%3A%22A%20Tribe%20Called%20Quest%22&fmt=json"
    );
}

#[test]
fn searches_by_length() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(&clock, [ok(&page(&["a"], 1))]);
    let lengths = [Duration::from_secs(2), Duration::from_secs(4)];
    let mut client = setup.client(&web);
    assert_eq!(client.search_lengths(&lengths).unwrap()[0].id, "a");
    let requests = web.requests.borrow();
    assert!(requests[0].1.contains("&toc=1+2+600+150+300&"));
    // There's nothing to ask.
    assert_eq!(client.search_lengths(&[]).unwrap(), []);
}

#[test]
fn waits_when_it_is_busy() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(
        &clock,
        [
            status(503, Some(1)),
            status(503, Some(20)),
            status(429, None),
            ok(&souvlaki("one")),
        ],
    );
    assert!(setup.client(&web).release("one").unwrap().is_some());
    let requests = web.requests.borrow();
    let pauses: Vec<_> = requests
        .windows(2)
        .map(|pair| pair[1].0.duration_since(pair[0].0).unwrap().as_millis())
        .collect();
    assert_eq!(pauses, [1100, 20_000, 3000]);
}

/// "Busy" isn't the same as "nothing found", and asking again has to work.
#[test]
fn gives_up_but_does_not_remember_it() {
    let setup = Setup::new();
    let clock = setup.clock();
    let busy = (0..12).map(|_| status(503, Some(1)));
    let web = web(&clock, busy.chain([ok(&souvlaki("one"))]));
    let mut client = setup.client(&web);
    assert!(matches!(client.release("one"), Err(Error::Busy)));
    let waited = clock.now.get().duration_since(setup.start).unwrap();
    assert!(waited > Duration::from_secs(60) && waited < Duration::from_secs(120));
    assert!(client.release("one").unwrap().is_some());
}

#[test]
fn does_not_wait_for_an_hour() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(&clock, [status(503, Some(3600))]);
    let result = setup.client(&web).release("one");
    assert!(matches!(result, Err(Error::Busy)));
    assert_eq!(clock.now.get(), setup.start);
}

#[test]
fn tries_again_when_the_connection_is_lost() {
    let setup = Setup::new();
    let clock = setup.clock();
    let replies = [lost(), status(503, None), lost(), ok(&souvlaki("one"))];
    let web = web(&clock, replies.into_iter().chain([lost(), lost(), lost()]));
    let mut client = setup.client(&web);
    assert!(client.release("one").unwrap().is_some());
    assert!(matches!(client.release("two"), Err(Error::Unreachable(_))));
}

#[test]
fn does_not_insist_when_refused() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(&clock, [status(400, None)]);
    let result = setup.client(&web).release("one");
    assert!(matches!(result, Err(Error::Refused(400))));
}

/// Something between here and MusicBrainz may answer instead of it.
#[test]
fn does_not_mistake_other_answers_for_no_results() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(&clock, [ok(&json!({"error": "?"})), ok(&json!("hello"))]);
    let mut client = setup.client(&web);
    for _ in 0..2 {
        let result = client.search(&Query::Text("souvlaki".to_owned()));
        assert!(matches!(result, Err(Error::Unexpected(_))));
    }
}

#[test]
fn asks_once_per_second_even_with_two_clients() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(&clock, (0..6).map(|_| ok(&souvlaki("one"))));
    let mut clients = [setup.client(&web), setup.client(&web)];
    for id in ["a", "b", "c"] {
        for client in &mut clients {
            client.refresh = true;
            client.release(id).unwrap();
        }
    }
    let requests = web.requests.borrow();
    for pair in requests.windows(2) {
        assert!(pair[1].0.duration_since(pair[0].0).unwrap() > Duration::from_secs(1));
    }
}

/// Two real clients at the same time would block forever if one kept the lock.
#[test]
fn waits_for_the_other_client() {
    let setup = Setup::new();
    let path = setup.folder.path().join("new folder/pace");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = fs::File::create(path).unwrap();
    file.lock().unwrap();
    let clock = FakeClock {
        now: Cell::new(setup.start),
        stop: Some((setup.start + HOUR, &setup.cancel)),
    };
    let web = web(&clock, []);
    let result = setup.client(&web).release("one");
    assert!(matches!(result, Err(Error::Cancelled)));
}

#[test]
fn copes_with_a_strange_time_of_the_last_request() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(&clock, (0..4).map(|_| ok(&souvlaki("one"))));
    let mut client = setup.client(&web);
    client.refresh = true;
    client.release("one").unwrap();
    let path = setup.folder.path().join("new folder/pace");
    let future = setup.start + 1000 * HOUR;
    let future = future.duration_since(UNIX_EPOCH).unwrap().as_millis();
    for time in [future.to_string(), u64::MAX.to_string(), "?".to_owned()] {
        fs::write(&path, time).unwrap();
        client.release("one").unwrap();
    }
    let waited = clock.now.get().duration_since(setup.start).unwrap();
    assert!(waited < Duration::from_secs(4));
}

#[test]
fn stops_while_waiting() {
    let setup = Setup::new();
    let clock = FakeClock {
        now: Cell::new(setup.start),
        stop: Some((setup.start + Duration::from_secs(5), &setup.cancel)),
    };
    let web = web(&clock, [status(503, Some(30))]);
    let result = setup.client(&web).release("one");
    assert!(matches!(result, Err(Error::Cancelled)));
    let waited = clock.now.get().duration_since(setup.start).unwrap();
    assert!(waited < Duration::from_secs(6));
}

#[test]
fn remembers_answers() {
    let setup = Setup::new();
    let clock = setup.clock();
    let first = web(&clock, [ok(&souvlaki("one")), status(404, None)]);
    let mut client = setup.client(&first);
    let release = client.release("one").unwrap();
    assert_eq!(client.release("gone").unwrap(), None);

    // Another client that uses the same file.
    let second = web(&clock, [status(404, None), ok(&souvlaki("new"))]);
    let mut client = setup.client(&second);
    assert_eq!(client.release("one").unwrap(), release);
    assert_eq!(client.release("gone").unwrap(), None);
    assert!(second.requests.borrow().is_empty());

    client.refresh = true;
    assert_eq!(client.release("one").unwrap(), None);
    client.refresh = false;
    assert_eq!(client.release("one").unwrap(), None);
    clock.now.set(setup.start + 24 * 31 * HOUR);
    assert_eq!(client.release("one").unwrap().unwrap().id, "new");
}

#[test]
fn forgets_searches_sooner() {
    let setup = Setup::new();
    let clock = setup.clock();
    let web = web(&clock, [ok(&page(&[], 0)), ok(&page(&["a"], 1))]);
    let mut client = setup.client(&web);
    let query = Query::Barcode("077778826323".to_owned());
    assert_eq!(client.search(&query).unwrap(), []);
    clock.now.set(setup.start + 24 * 6 * HOUR);
    assert_eq!(client.search(&query).unwrap(), []);
    clock.now.set(setup.start + 24 * 8 * HOUR);
    assert_eq!(client.search(&query).unwrap().len(), 1);
}
