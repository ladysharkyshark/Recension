//! Asks MusicBrainz about releases.
//!
//! MusicBrainz wants [at most one request per second][limit] and is often too
//! busy to answer. So a [`Client`] waits between requests, tries again when it
//! should, and keeps every answer in a [`Cache`].
//!
//! `musicbrainz_rs` would be the obvious choice for this. As of 0.15.0 it
//! doesn't escape `&` in searches, fails if a release has a language it doesn't
//! know, and has no rate limit without async.
//!
//! [limit]: https://musicbrainz.org/doc/MusicBrainz_API/Rate_Limiting
#![forbid(unsafe_code)]

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use recension_match::Release;
use serde::Serialize;
use serde::de::DeserializeOwned;

mod answer;
mod cache;
mod pace;
mod query;
mod web;

pub use answer::Found;
pub use cache::Cache;
pub use pace::Pace;
pub use query::{Link, Query};
pub use web::{Clock, Reply, SystemClock, Ureq, Web, WebError};

/// How often to ask if MusicBrainz is busy. With the pauses, that takes more than
/// a minute.
const TRIES: u32 = 12;

/// How long to wait at most before asking again.
/// Unless MusicBrainz wants more.
const LONGEST_PAUSE: Duration = Duration::from_secs(10);

/// If MusicBrainz wants a longer pause than this, someone has to try again later.
const PATIENCE: Duration = Duration::from_secs(60);

/// Search results change whenever someone adds a release.
const KEEP_SEARCHES: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Releases rarely change.
const KEEP_RELEASES: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How many releases to ask for at once. More aren't allowed.
const PAGE: usize = 100;

/// Why there is no answer. None of these mean that nothing was found.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// It said so too many times in a row.
    #[error("MusicBrainz is too busy right now, try again later")]
    Busy,
    /// It couldn't be reached.
    #[error("couldn't reach MusicBrainz: {0}")]
    Unreachable(String),
    /// It answered with this HTTP status.
    #[error("MusicBrainz refused the request (HTTP {0})")]
    Refused(u16),
    /// It answered with something else than expected.
    #[error("couldn't understand MusicBrainz's answer: {0}")]
    Unexpected(#[from] serde_json::Error),
    /// The file that keeps the pace couldn't be used.
    #[error("couldn't keep the pace for MusicBrainz: {0}")]
    Pace(io::Error),
    /// The saved answers couldn't be used.
    #[error("couldn't use the saved answers from MusicBrainz: {0}")]
    Cache(#[from] rusqlite::Error),
    /// Someone asked to stop.
    #[error("stopped")]
    Cancelled,
}

/// Asks MusicBrainz.
#[derive(Debug)]
pub struct Client<'a, W, C> {
    /// How to reach it.
    pub web: W,
    /// Tells the time, and waits.
    pub clock: C,
    /// Keeps other instances of Recension from asking at the same time.
    pub pace: Pace,
    /// The answers so far.
    pub cache: Cache,
    /// Whether to ask again even if there's a saved answer.
    pub refresh: bool,
    /// Stops everything when it becomes true.
    pub cancel: &'a AtomicBool,
}

impl<W: Web, C: Clock> Client<'_, W, C> {
    /// Searches for releases. The best results come first.
    ///
    /// # Errors
    ///
    /// If there is no answer.
    pub fn search(&mut self, query: &Query) -> Result<Vec<Found>, Error> {
        let path = format!("release?limit=25&query={}", query::escape(&query.lucene()));
        let found = self.ask(&path, KEEP_SEARCHES, answer::search)?;
        Ok(found.unwrap_or_default())
    }

    /// Searches for releases with one disc whose tracks have these lengths.
    ///
    /// This finds other music too, especially for short discs.
    ///
    /// # Errors
    ///
    /// If there is no answer.
    pub fn search_lengths(&mut self, lengths: &[Duration]) -> Result<Vec<Found>, Error> {
        let Some(contents) = query::table_of_contents(lengths) else {
            return Ok(Vec::new());
        };
        let path = format!(
            "discid/-?cdstubs=no&media-format=all&inc=release-groups+artist-credits&toc={contents}"
        );
        let found = self.ask(&path, KEEP_SEARCHES, answer::search)?;
        Ok(found.unwrap_or_default())
    }

    /// All editions of an album, with their tracks. The ID is that of its
    /// release group.
    ///
    /// # Errors
    ///
    /// If there is no answer.
    pub fn editions(&mut self, group: &str) -> Result<Vec<Release>, Error> {
        let mut releases = Vec::new();
        loop {
            let path = format!(
                "release?release-group={}&inc=recordings+media+labels+artist-credits+isrcs+release-groups&limit={PAGE}&offset={}",
                query::escape(group),
                releases.len(),
            );
            let Some(page) = self.ask(&path, KEEP_RELEASES, answer::page)? else {
                return Ok(releases);
            };
            // There can be fewer than asked for, because of their many tracks.
            let is_last = page.releases.is_empty();
            releases.extend(page.releases);
            if is_last || releases.len() >= page.total {
                return Ok(releases);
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
    pub fn release(&mut self, id: &str) -> Result<Option<Release>, Error> {
        let path = format!(
            "release/{}?inc=recordings+media+labels+artist-credits+isrcs+release-groups",
            query::escape(id)
        );
        self.ask(&path, KEEP_RELEASES, answer::release)
    }

    /// The saved answer, or a new one. `None` means that the thing in question
    /// doesn't exist.
    fn ask<T: Serialize + DeserializeOwned>(
        &mut self,
        path: &str,
        keep: Duration,
        read: impl Fn(&[u8]) -> serde_json::Result<T>,
    ) -> Result<Option<T>, Error> {
        if !self.refresh
            && let Some(saved) = self.cache.get(path, self.clock.now(), keep)?
            // A later version may save something else.
            && let Ok(answer) = serde_json::from_slice(&saved)
        {
            return Ok(answer);
        }
        let answer = match self.fetch(path)? {
            Some(body) => Some(read(&body)?),
            None => None,
        };
        let saved = serde_json::to_vec(&answer)?;
        self.cache.put(path, self.clock.now(), &saved)?;
        Ok(answer)
    }

    fn fetch(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
        let url = format!("https://musicbrainz.org/ws/2/{path}&fmt=json");
        let mut lost = 0;
        for attempt in 1..=TRIES {
            let reply = self
                .pace
                .next(&self.clock, self.cancel, || self.web.get(&url))?;
            let mut pause = LONGEST_PAUSE.min(Duration::from_secs(1) * attempt);
            match reply {
                Ok(Reply {
                    status: 200, body, ..
                }) => return Ok(Some(body)),
                Ok(Reply { status: 404, .. }) => return Ok(None),
                Ok(Reply {
                    status: 429 | 500..=599,
                    retry_after,
                    ..
                }) => {
                    pause = pause.max(retry_after.unwrap_or_default());
                    if pause > PATIENCE {
                        break;
                    }
                }
                Ok(Reply { status, .. }) => return Err(Error::Refused(status)),
                // Losing a connection or two is normal. More means that there's
                // no network.
                Err(error) => {
                    lost += 1;
                    if lost == 3 {
                        return Err(Error::Unreachable(error.0));
                    }
                }
            }
            if attempt < TRIES {
                pace::sleep(&self.clock, self.cancel, pause)?;
            }
        }
        Err(Error::Busy)
    }
}

fn is_cancelled(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}
