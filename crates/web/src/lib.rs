//! Finds lyrics on [lrcmux](https://lrcmux.dev) and covers in the
//! [Cover Art Archive](https://coverartarchive.org).
//!
//! lrcmux gets the artist, the title, the length and the ISRC of a song. The Cover
//! Art Archive gets the MusicBrainz ID of an album. Nothing else leaves the computer.
#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use recension_core::lyrics::fits;
use ureq::Agent;

const LYRICS: &str = "https://api.lrcmux.dev/get";
const COVERS: &str = "https://coverartarchive.org";

/// The largest version that isn't the original. Originals can be scans with more than
/// 100 MB.
const COVER: &str = "front-1200";

/// No cover or lyrics are this large.
const MOST_BYTES: u64 = 50 << 20;

/// How long one request may take.
const TIMEOUT: Duration = Duration::from_secs(60);

/// How long to wait before each new attempt, unless the server says how long.
const PAUSES: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(4),
    Duration::from_secs(15),
];

/// Waiting even longer is worse than going on without an answer.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// Why there is no answer. None of these mean that nothing was found.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// There was no answer, or no complete one.
    #[error("couldn't reach {site}: {reason}")]
    Unreachable {
        /// The name of the website.
        site: &'static str,
        /// What went wrong.
        reason: String,
    },
    /// The answer was an error.
    #[error("{site} refused with status {status}")]
    Refused {
        /// The name of the website.
        site: &'static str,
        /// The HTTP status.
        status: u16,
    },
    /// Someone asked to stop.
    #[error("stopped")]
    Cancelled,
}

/// What a server sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// The HTTP status.
    pub status: u16,
    /// How long it wants us to wait before the next request.
    pub retry_after: Option<Duration>,
    /// The content.
    pub body: Vec<u8>,
}

/// Something that asks servers. It's [`Agent`], or a pretend one in tests.
pub trait Transport {
    /// Asks for `url` with these parameters, and follows redirects.
    ///
    /// # Errors
    ///
    /// If there's no complete answer. An HTTP error is an answer.
    fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<Answer, String>;

    /// Does nothing for this long.
    fn wait(&self, time: Duration);
}

/// Makes the usual connection.
#[must_use]
pub fn connect() -> Agent {
    let name = concat!(
        "Recension/",
        env!("CARGO_PKG_VERSION"),
        " ( ",
        env!("CARGO_PKG_REPOSITORY"),
        " )"
    );
    Agent::config_builder()
        .user_agent(name)
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        .build()
        .into()
}

impl Transport for Agent {
    fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<Answer, String> {
        let request = Agent::get(self, url).query_pairs(query.iter().copied());
        let mut answer = request.call().map_err(|error| error.to_string())?;
        let retry_after = answer.headers().get("retry-after");
        let retry_after = retry_after.and_then(|seconds| seconds.to_str().ok()?.parse().ok());
        let status = answer.status().as_u16();
        let body = answer.body_mut().with_config().limit(MOST_BYTES);
        Ok(Answer {
            status,
            retry_after: retry_after.map(Duration::from_secs),
            body: body.read_to_vec().map_err(|error| error.to_string())?,
        })
    }

    fn wait(&self, time: Duration) {
        thread::sleep(time);
    }
}

/// What's known about a song without lyrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Song<'a> {
    /// The artist.
    pub artist: &'a str,
    /// The title.
    pub title: &'a str,
    /// The code that its record company gave it.
    pub isrc: Option<&'a str>,
    /// How long it is.
    pub length: Duration,
}

/// The front of an album.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cover {
    /// The image file.
    pub content: Vec<u8>,
    /// Whether it belongs to this very edition. Others can look different.
    pub is_exact: bool,
}

/// Asks lrcmux and the Cover Art Archive.
#[derive(Debug)]
pub struct Client<'a, T: Transport = Agent> {
    /// The connection, usually from [`connect`].
    pub transport: T,
    /// Stops everything when it becomes true. A request that has already begun can
    /// still take a moment.
    pub cancel: &'a AtomicBool,
}

impl<T: Transport> Client<'_, T> {
    /// Looks for lyrics with timestamps. Lyrics that go on after the song has ended
    /// belong to another version of it, so they don't count.
    ///
    /// # Errors
    ///
    /// If there is no answer.
    pub fn lyrics(&self, song: &Song<'_>) -> Result<Option<String>, Error> {
        let length = song.length.as_secs().to_string();
        let mut query = vec![
            ("artist", song.artist),
            ("title", song.title),
            ("duration", &length),
            ("level", "line"),
            ("format", "lrc"),
            // Otherwise there could be lyrics without timestamps.
            ("strict", "true"),
        ];
        query.extend(song.isrc.map(|isrc| ("isrc", isrc)));
        let lyrics = self.ask("lrcmux", LYRICS, &query)?;
        let lyrics = lyrics.and_then(|lyrics| String::from_utf8(lyrics).ok());
        Ok(lyrics.filter(|lyrics| fits(lyrics, song.length)))
    }

    /// Gets the front cover of a release. If it has none, this takes the one that
    /// people chose for all editions in its release group.
    ///
    /// # Errors
    ///
    /// If there is no answer.
    pub fn cover(&self, release: &str, group: &str) -> Result<Option<Cover>, Error> {
        for (kind, id) in [("release", release), ("release-group", group)] {
            if id.is_empty() {
                continue;
            }
            let url = format!("{COVERS}/{kind}/{id}/{COVER}");
            if let Some(content) = self.ask("the Cover Art Archive", &url, &[])? {
                return Ok(Some(Cover {
                    content,
                    is_exact: kind == "release",
                }));
            }
        }
        Ok(None)
    }

    /// `None` means that the thing in question doesn't exist.
    fn ask(
        &self,
        site: &'static str,
        url: &str,
        query: &[(&str, &str)],
    ) -> Result<Option<Vec<u8>>, Error> {
        let mut pauses = PAUSES.into_iter();
        loop {
            self.check()?;
            let (error, wanted) = match self.transport.get(url, query) {
                Ok(answer) => match answer.status {
                    200 => return Ok(Some(answer.body)),
                    404 => return Ok(None),
                    status => {
                        let error = Error::Refused { site, status };
                        if status != 429 && status < 500 {
                            return Err(error);
                        }
                        (error, answer.retry_after)
                    }
                },
                Err(reason) => (Error::Unreachable { site, reason }, None),
            };
            let Some(pause) = pauses.next() else {
                return Err(error);
            };
            let pause = wanted.unwrap_or(pause);
            if pause > LONGEST_PAUSE {
                return Err(error);
            }
            self.pause(pause)?;
        }
    }

    /// Waits, but not after someone asked to stop.
    fn pause(&self, mut time: Duration) -> Result<(), Error> {
        while !time.is_zero() {
            self.check()?;
            let step = time.min(Duration::from_millis(100));
            self.transport.wait(step);
            time -= step;
        }
        Ok(())
    }

    fn check(&self) -> Result<(), Error> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        Ok(())
    }
}
