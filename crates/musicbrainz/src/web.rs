//! What a [`Client`](crate::Client) needs from the outside. Tests replace it.

use std::fmt;
use std::thread;
use std::time::{Duration, SystemTime};

use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

/// MusicBrainz wants to know who's asking, and how to reach them.
const USER_AGENT: &str = concat!(
    "Recension/",
    env!("CARGO_PKG_VERSION"),
    " ( ",
    env!("CARGO_PKG_REPOSITORY"),
    " )"
);

/// No answer should be larger than this. The largest so far had half a megabyte.
const LARGEST: u64 = 32 * 1024 * 1024;

/// Gets things from the web.
pub trait Web {
    /// Asks for `url` once.
    ///
    /// # Errors
    ///
    /// If there was no answer at all. A bad status isn't an error.
    fn get(&self, url: &str) -> Result<Reply, WebError>;
}

/// An answer from a web server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    /// The HTTP status, like 200.
    pub status: u16,
    /// How long the server wants us to wait.
    pub retry_after: Option<Duration>,
    /// The contents.
    pub body: Vec<u8>,
}

/// Why there was no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebError(pub String);

/// Tells the time.
pub trait Clock {
    /// What time it is.
    fn now(&self) -> SystemTime;
    /// Waits.
    fn sleep(&self, time: Duration);
}

/// The real time.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn sleep(&self, time: Duration) {
        thread::sleep(time);
    }
}

/// The real web.
#[derive(Clone)]
pub struct Ureq(Agent);

impl Default for Ureq {
    fn default() -> Self {
        let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier);
        let config = Agent::config_builder()
            .user_agent(USER_AGENT)
            .https_only(true)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .tls_config(tls.build());
        Self(config.build().into())
    }
}

impl fmt::Debug for Ureq {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Ureq")
    }
}

impl Web for Ureq {
    fn get(&self, url: &str) -> Result<Reply, WebError> {
        let error = |error: ureq::Error| WebError(error.to_string());
        let mut response = self.0.get(url).call().map_err(error)?;
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .map(Duration::from_secs);
        let status = response.status().as_u16();
        let body = response.body_mut().with_config().limit(LARGEST);
        Ok(Reply {
            status,
            retry_after,
            body: body.read_to_vec().map_err(error)?,
        })
    }
}
