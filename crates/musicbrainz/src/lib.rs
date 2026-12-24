//! Asks MusicBrainz about releases, and keeps the answers.
//!
//! [`musicbrainz_api`] does the asking. It also waits between requests, and for as
//! long as MusicBrainz is busy. This crate adds what Recension needs on top: a
//! [`Cache`], a way to stop at any time, and the types of [`recension_match`].
#![forbid(unsafe_code)]

use std::fmt::Debug;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, SystemTime};

use musicbrainz_api::BlockingClient;
use musicbrainz_api::config::{ConfigError, Contact, UserAgent};
use musicbrainz_api::endpoint::Endpoint;
use musicbrainz_api::ids::Mbid;
use musicbrainz_api::model;
use musicbrainz_api::query::{
    Browse, DiscLookup, Limit, Lookup, Rel, RelLevel, ReleaseBrowseInc, ReleaseInc, Search,
};
use musicbrainz_api::transport::{BlockingTransport, TransportErrorKind};
use recension_match::{Credits, Release};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

mod cache;
mod convert;
mod query;

pub use cache::Cache;
pub use convert::Found;
pub use musicbrainz_api as api;
pub use musicbrainz_api_ureq::UreqTransport;
pub use query::{Link, Query};

/// Search results change whenever someone adds a release.
const KEEP_SEARCHES: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Changes whenever [`Release`] gets new fields, so that saved answers without them
/// aren't used.
const RELEASES: u32 = 2;

/// The same for [`Credits`].
const CREDITS: u32 = 1;

/// Releases rarely change.
const KEEP_RELEASES: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How long to keep trying when MusicBrainz is busy. The second or third request
/// usually gets through, but waiting longer is better than failing.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

/// How often to ask again after a connection broke in the middle. `musicbrainz_api`
/// only does that if there was no connection at all.
const LOST_CONNECTIONS: u32 = 2;

/// Why there is no answer. None of these mean that nothing was found.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// It said so for ten minutes.
    #[error("MusicBrainz is too busy right now, try again later")]
    Busy,
    /// It answered with something else than expected.
    #[error("couldn't understand MusicBrainz's answer: {0}")]
    Unexpected(musicbrainz_api::Error),
    /// It couldn't be reached, or refused the request.
    #[error("couldn't ask MusicBrainz: {0}")]
    Failed(musicbrainz_api::Error),
    /// The saved answers couldn't be used.
    #[error("couldn't use the saved answers from MusicBrainz: {0}")]
    Cache(#[from] rusqlite::Error),
    /// Someone asked to stop.
    #[error("stopped")]
    Cancelled,
}

impl From<musicbrainz_api::Error> for Error {
    fn from(error: musicbrainz_api::Error) -> Self {
        match error {
            musicbrainz_api::Error::RateLimited { .. } => Self::Busy,
            musicbrainz_api::Error::Decode { .. } => Self::Unexpected(error),
            _ => Self::Failed(error),
        }
    }
}

/// Connects to MusicBrainz, at the pace it wants. All programs of this user that do
/// it like this share one pace.
///
/// # Errors
///
/// Only if there's a mistake in here.
pub fn connect() -> Result<BlockingClient<UreqTransport>, ConfigError> {
    let contact = Contact::url(env!("CARGO_PKG_REPOSITORY"));
    musicbrainz_api_ureq::builder()
        .user_agent(UserAgent::new(
            "Recension",
            env!("CARGO_PKG_VERSION"),
            contact,
        )?)
        .deadline(PATIENCE)
        .coordinate_across_processes()
        .build()
}

/// Asks MusicBrainz, unless there's a saved answer.
#[derive(Debug)]
pub struct Client<'a, T: BlockingTransport = UreqTransport> {
    /// The connection, usually from [`connect`].
    pub api: BlockingClient<T>,
    /// The answers so far.
    pub cache: Cache,
    /// Whether to ask again even if there's a saved answer.
    pub refresh: bool,
    /// Stops everything when it becomes true.
    pub cancel: &'a AtomicBool,
}

/// Some of the editions of an album.
#[derive(Debug, Serialize, Deserialize)]
struct Page {
    /// How many there are on all pages.
    total: u32,
    releases: Vec<Release>,
}

impl<T: BlockingTransport + 'static> Client<'_, T> {
    /// Searches for releases. The best results come first.
    ///
    /// # Errors
    ///
    /// If there is no answer.
    pub fn search(&self, query: &Query) -> Result<Vec<Found>, Error> {
        let query = query.release_query();
        let question = format!("search {}", query.to_lucene());
        let search = Search::<model::Release>::new(query);
        let found = self.ask(&question, KEEP_SEARCHES, search, |page| {
            let releases = page.items.into_iter();
            releases.map(|result| result.item.into()).collect()
        })?;
        Ok(found.unwrap_or_default())
    }

    /// Searches for releases with one disc whose tracks have these lengths.
    ///
    /// This finds other music too, especially for short discs.
    ///
    /// # Errors
    ///
    /// If there is no answer.
    pub fn search_lengths(&self, lengths: &[Duration]) -> Result<Vec<Found>, Error> {
        let Some(contents) = query::table_of_contents(lengths) else {
            return Ok(Vec::new());
        };
        let question = format!("lengths {contents}");
        let lookup = DiscLookup::by_toc(contents)
            .cdstubs(false)
            .all_media_formats()
            .with(ReleaseInc::ReleaseGroups)
            .with(ReleaseInc::ArtistCredits);
        let found = self.ask(&question, KEEP_SEARCHES, lookup, |result| {
            let releases = result.releases().iter().cloned();
            releases.map(Found::from).collect()
        })?;
        Ok(found.unwrap_or_default())
    }

    /// All editions of an album, with their tracks.
    ///
    /// # Errors
    ///
    /// If there is no answer.
    pub fn editions(&self, group: Mbid<model::ReleaseGroup>) -> Result<Vec<Release>, Error> {
        let mut releases = Vec::new();
        loop {
            let offset = u32::try_from(releases.len()).unwrap_or(u32::MAX);
            let question = format!("editions {RELEASES} {group} {offset}");
            let browse = Browse::<model::Release>::by(group)
                .with(ReleaseBrowseInc::Recordings)
                .with(ReleaseBrowseInc::Media)
                .with(ReleaseBrowseInc::Labels)
                .with(ReleaseBrowseInc::ArtistCredits)
                .with(ReleaseBrowseInc::Isrcs)
                .with(ReleaseBrowseInc::ReleaseGroups)
                .limit(Limit::MAX)
                .offset(offset);
            let page = self.ask(&question, KEEP_RELEASES, browse, |page| Page {
                total: page.count,
                releases: page.items.into_iter().map(convert::release).collect(),
            })?;
            // A page can have fewer than we asked for, because of their many tracks.
            match page {
                Some(page) if !page.releases.is_empty() => {
                    releases.extend(page.releases);
                    if releases.len() >= page.total as usize {
                        return Ok(releases);
                    }
                }
                _ => return Ok(releases),
            }
        }
    }

    /// One release, or nothing if there's none with this ID.
    ///
    /// The result has another ID if the release became part of that one.
    ///
    /// # Errors
    ///
    /// If there is no answer.
    pub fn release(&self, id: Mbid<model::Release>) -> Result<Option<Release>, Error> {
        let lookup = Lookup::new(id)
            .with(ReleaseInc::Recordings)
            .with(ReleaseInc::Media)
            .with(ReleaseInc::Labels)
            .with(ReleaseInc::ArtistCredits)
            .with(ReleaseInc::Isrcs)
            .with(ReleaseInc::ReleaseGroups);
        let question = format!("release {RELEASES} {id}");
        self.ask(&question, KEEP_RELEASES, lookup, convert::release)
    }

    /// Who made the songs of a release, and their genres. Nothing if there's no
    /// release with this ID.
    ///
    /// # Errors
    ///
    /// If there is no answer.
    pub fn credits(&self, id: Mbid<model::Release>) -> Result<Option<Credits>, Error> {
        let lookup = Lookup::new(id)
            .with(ReleaseInc::Recordings)
            .with(ReleaseInc::ReleaseGroups)
            .with(ReleaseInc::ArtistCredits)
            .with(ReleaseInc::Genres)
            .with(ReleaseInc::Rel(Rel::Artist))
            .with(ReleaseInc::Rel(Rel::Work))
            .with(ReleaseInc::Rel(Rel::Url))
            .with(ReleaseInc::Level(RelLevel::Recording))
            .with(ReleaseInc::Level(RelLevel::Work));
        let question = format!("credits {CREDITS} {id}");
        self.ask(&question, KEEP_RELEASES, lookup, convert::credits)
    }

    /// The saved answer, or a new one. `None` means that the thing in question
    /// doesn't exist.
    fn ask<E, A>(
        &self,
        question: &str,
        keep: Duration,
        endpoint: E,
        convert: impl FnOnce(E::Output) -> A,
    ) -> Result<Option<A>, Error>
    where
        E: Endpoint + Send + 'static,
        E::Output: Send,
        A: Serialize + DeserializeOwned,
    {
        if !self.refresh
            && let Some(saved) = self.cache.get(question, SystemTime::now(), keep)?
            // A later version may save something else.
            && let Ok(answer) = serde_json::from_slice(&saved)
        {
            return Ok(answer);
        }
        let answer = match self.fetch(endpoint) {
            Ok(output) => Some(convert(output)),
            Err(Error::Failed(error)) if error.is_not_found() => None,
            Err(error) => return Err(error),
        };
        let saved = serde_json::to_vec(&answer).expect("it's only text and numbers");
        self.cache.put(question, SystemTime::now(), &saved)?;
        Ok(answer)
    }

    /// Asks on another thread, because it can take minutes and there's no way to
    /// interrupt it. If someone wants to stop, that thread ends on its own.
    fn fetch<E>(&self, endpoint: E) -> Result<E::Output, Error>
    where
        E: Endpoint + Send + 'static,
        E::Output: Send,
    {
        let (sender, receiver) = mpsc::channel();
        let api = self.api.clone();
        thread::spawn(move || {
            let mut result = api.execute(&endpoint);
            for _ in 0..LOST_CONNECTIONS {
                match &result {
                    Err(musicbrainz_api::Error::Transport(error))
                        if error.kind() == TransportErrorKind::Io =>
                    {
                        result = api.execute(&endpoint);
                    }
                    _ => break,
                }
            }
            sender.send(result)
        });
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            match receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(result) => return Ok(result?),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => unreachable!("it always sends a result"),
            }
        }
    }
}
