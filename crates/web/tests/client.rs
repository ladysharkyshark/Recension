//! Asks pretend servers.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use recension_web::{Answer, Client, Cover, Error, Song, Transport, connect};

const SYNCED: &str = "[00:23.10]Alison\n[00:25.00]I'm lost";

const SONG: Song<'_> = Song {
    artist: "Slowdive",
    title: "Alison",
    isrc: Some("GBAYE9300082"),
    length: Duration::from_millis(231_893),
};

/// Answers with these, one after the other.
#[derive(Default)]
struct FakeWeb<'a> {
    answers: RefCell<VecDeque<Result<Answer, String>>>,
    requests: RefCell<Vec<String>>,
    waited: Cell<Duration>,
    /// Someone presses cancel during the first pause.
    impatient: Option<&'a AtomicBool>,
}

impl Transport for &FakeWeb<'_> {
    fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<Answer, String> {
        let query = query.iter().map(|(name, value)| format!(" {name}={value}"));
        let request = url.to_owned() + &query.collect::<String>();
        self.requests.borrow_mut().push(request);
        let answer = self.answers.borrow_mut().pop_front();
        answer.expect("one request too many")
    }

    fn wait(&self, time: Duration) {
        self.waited.set(self.waited.get() + time);
        if let Some(cancel) = self.impatient {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

fn web<'a>(answers: impl IntoIterator<Item = Result<Answer, String>>) -> FakeWeb<'a> {
    FakeWeb {
        answers: RefCell::new(answers.into_iter().collect()),
        ..FakeWeb::default()
    }
}

fn answer(status: u16, body: &str) -> Result<Answer, String> {
    Ok(Answer {
        status,
        retry_after: None,
        body: body.into(),
    })
}

fn lyrics(web: &FakeWeb<'_>) -> Result<Option<String>, Error> {
    let cancel = AtomicBool::new(false);
    let client = Client {
        transport: web,
        cancel: web.impatient.unwrap_or(&cancel),
    };
    client.lyrics(&SONG)
}

fn cover(web: &FakeWeb<'_>) -> Result<Option<Cover>, Error> {
    let client = Client {
        transport: web,
        cancel: &AtomicBool::new(false),
    };
    client.cover("a", "b")
}

#[test]
fn finds_lyrics() {
    let web = web([answer(200, SYNCED)]);
    assert_eq!(lyrics(&web).unwrap().as_deref(), Some(SYNCED));
    assert_eq!(
        *web.requests.borrow(),
        [
            "https://api.lrcmux.dev/get artist=Slowdive title=Alison duration=231 \
          level=line format=lrc strict=true isrc=GBAYE9300082"
        ]
    );
}

#[test]
fn ignores_unsuitable_lyrics() {
    for unsuitable in ["Alison", "", "[09:00.00]from a longer version"] {
        assert_eq!(lyrics(&web([answer(200, unsuitable)])).unwrap(), None);
    }
    assert_eq!(lyrics(&web([answer(404, "{}")])).unwrap(), None);
}

#[test]
fn prefers_the_cover_of_the_edition() {
    let exact = web([answer(200, "image")]);
    assert!(cover(&exact).unwrap().unwrap().is_exact);
    let other = web([answer(404, ""), answer(200, "image")]);
    let found = cover(&other).unwrap().unwrap();
    assert_eq!((&found.content[..], found.is_exact), (&b"image"[..], false));
    assert_eq!(
        *other.requests.borrow(),
        [
            "https://coverartarchive.org/release/a/front-1200",
            "https://coverartarchive.org/release-group/b/front-1200"
        ]
    );
    let none = web([answer(404, ""), answer(404, "")]);
    assert_eq!(cover(&none).unwrap(), None);
}

/// A server in trouble mustn't look like one that has no lyrics.
#[test]
fn never_takes_an_error_for_nothing() {
    let busy = || answer(503, "");
    let web = web([busy(), Err("no route".into()), busy(), busy()]);
    let error = lyrics(&web).unwrap_err();
    assert!(matches!(error, Error::Refused { status: 503, .. }));
    assert_eq!(web.waited.get(), Duration::from_secs(20));

    let web = self::web([answer(400, "")]);
    assert!(matches!(
        lyrics(&web).unwrap_err(),
        Error::Refused { status: 400, .. }
    ));
}

#[test]
fn waits_as_long_as_the_server_wants() {
    let later = |seconds| {
        Ok(Answer {
            status: 429,
            retry_after: Some(Duration::from_secs(seconds)),
            body: Vec::new(),
        })
    };
    let web = web([later(7), answer(200, SYNCED)]);
    assert!(lyrics(&web).unwrap().is_some());
    assert_eq!(web.waited.get(), Duration::from_secs(7));

    let web = self::web([later(3600)]);
    assert!(lyrics(&web).is_err());
    assert_eq!(web.waited.get(), Duration::ZERO);
}

#[test]
fn stops_when_asked() {
    let cancel = AtomicBool::new(false);
    let web = FakeWeb {
        impatient: Some(&cancel),
        ..web([answer(503, "")])
    };
    assert!(matches!(lyrics(&web).unwrap_err(), Error::Cancelled));
    assert!(web.waited.get() < Duration::from_secs(1));
}

/// Goes through a real connection, but not further than this computer.
#[test]
fn speaks_http() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            request.extend(byte);
        }
        let answer = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 7\r\n\
                      Content-Length: 4\r\nConnection: close\r\n\r\nbusy";
        stream.write_all(answer.as_bytes()).unwrap();
        String::from_utf8(request).unwrap()
    });
    let url = format!("http://{address}/get");
    let query = [("title", "Jóga & more")];
    let agent = connect();
    let answer = Transport::get(&agent, &url, &query);
    let expected = Answer {
        status: 429,
        retry_after: Some(Duration::from_secs(7)),
        body: b"busy".into(),
    };
    assert_eq!(answer, Ok(expected));
    let request = server.join().unwrap();
    assert!(
        request.starts_with("GET /get?title=J%C3%B3ga%20%26%20more HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(request.contains("Recension/"), "{request}");
}
