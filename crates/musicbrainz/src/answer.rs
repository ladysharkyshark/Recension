//! What MusicBrainz answers, reduced to what matters here.
//!
//! Everything that isn't essential is optional, so that one odd release doesn't
//! hide the others.

use std::time::Duration;

use recension_match::Release;
use recension_match::release::{Disc, Label, Track};
use serde::{Deserialize, Serialize};

/// A search result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    /// The ID of the release.
    pub id: String,
    /// The ID of its release group.
    pub group: String,
    /// The title.
    pub title: String,
    /// The artist.
    pub artist: String,
    /// How many tracks it has on all discs.
    pub tracks: usize,
}

/// Some of the editions of an album.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Page {
    /// How many there are on all pages.
    pub(crate) total: usize,
    pub(crate) releases: Vec<Release>,
}

pub(crate) fn search(body: &[u8]) -> serde_json::Result<Vec<Found>> {
    let answer: RawPage = serde_json::from_slice(body)?;
    Ok(answer.releases.into_iter().map(Found::from).collect())
}

pub(crate) fn page(body: &[u8]) -> serde_json::Result<Page> {
    let answer: RawPage = serde_json::from_slice(body)?;
    Ok(Page {
        total: answer.release_count,
        releases: answer.releases.into_iter().map(Release::from).collect(),
    })
}

pub(crate) fn release(body: &[u8]) -> serde_json::Result<Release> {
    serde_json::from_slice::<RawRelease>(body).map(Release::from)
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawPage {
    // An error message without this shouldn't look like no results.
    releases: Vec<RawRelease>,
    #[serde(default)]
    release_count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawRelease {
    id: String,
    title: String,
    disambiguation: Option<String>,
    status: Option<String>,
    date: Option<String>,
    country: Option<String>,
    release_events: Option<Vec<RawEvent>>,
    barcode: Option<String>,
    release_group: Option<RawGroup>,
    artist_credit: Option<Vec<RawCredit>>,
    label_info: Option<Vec<RawLabelInfo>>,
    media: Option<Vec<RawMedium>>,
}

#[derive(Deserialize)]
struct RawGroup {
    id: String,
}

#[derive(Deserialize)]
struct RawCredit {
    name: String,
    joinphrase: Option<String>,
}

#[derive(Deserialize)]
struct RawEvent {
    area: Option<RawArea>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawArea {
    #[serde(rename = "iso-3166-1-codes")]
    codes: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawLabelInfo {
    catalog_number: Option<String>,
    label: Option<RawLabel>,
}

#[derive(Deserialize)]
struct RawLabel {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawMedium {
    format: Option<String>,
    title: Option<String>,
    track_count: Option<usize>,
    tracks: Option<Vec<RawTrack>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawTrack {
    id: String,
    position: u32,
    title: String,
    length: Option<u64>,
    artist_credit: Option<Vec<RawCredit>>,
    recording: Option<RawRecording>,
}

#[derive(Deserialize)]
struct RawRecording {
    id: String,
    isrcs: Option<Vec<String>>,
}

impl From<RawRelease> for Found {
    fn from(raw: RawRelease) -> Self {
        let media = raw.media.unwrap_or_default();
        Self {
            id: raw.id,
            group: raw.release_group.map(|group| group.id).unwrap_or_default(),
            title: raw.title,
            artist: credit(raw.artist_credit),
            tracks: media.iter().filter_map(|medium| medium.track_count).sum(),
        }
    }
}

impl From<RawRelease> for Release {
    fn from(raw: RawRelease) -> Self {
        let areas = raw.release_events.into_iter().flatten();
        let mut countries: Vec<_> = areas
            .filter_map(|event| event.area?.codes)
            .flatten()
            .collect();
        if let Some(country) = raw.country
            && !countries.contains(&country)
        {
            countries.push(country);
        }
        let labels = raw.label_info.into_iter().flatten();
        Self {
            id: raw.id,
            group: raw.release_group.map(|group| group.id).unwrap_or_default(),
            title: raw.title,
            comment: raw.disambiguation.unwrap_or_default(),
            artist: credit(raw.artist_credit),
            is_official: raw.status.as_deref() == Some("Official"),
            date: raw.date.filter(|date| !date.is_empty()),
            countries,
            barcode: raw.barcode.filter(|barcode| !barcode.is_empty()),
            labels: labels
                .map(|info| Label {
                    name: info.label.and_then(|label| label.name),
                    catalog_number: info.catalog_number,
                })
                .collect(),
            discs: raw.media.into_iter().flatten().map(Disc::from).collect(),
        }
    }
}

impl From<RawMedium> for Disc {
    fn from(raw: RawMedium) -> Self {
        let tracks = raw.tracks.into_iter().flatten();
        Self {
            format: raw.format,
            title: raw.title.unwrap_or_default(),
            tracks: tracks.map(Track::from).collect(),
        }
    }
}

impl From<RawTrack> for Track {
    fn from(raw: RawTrack) -> Self {
        let (recording, isrcs) = raw
            .recording
            .map(|recording| (recording.id, recording.isrcs.unwrap_or_default()))
            .unwrap_or_default();
        Self {
            id: raw.id,
            recording,
            position: raw.position,
            title: raw.title,
            artist: credit(raw.artist_credit),
            length: raw.length.map(Duration::from_millis),
            isrcs,
        }
    }
}

/// Like `Simon & Garfunkel`, where ` & ` joins two artists.
fn credit(artists: Option<Vec<RawCredit>>) -> String {
    let mut credit = String::new();
    for artist in artists.into_iter().flatten() {
        credit += &artist.name;
        credit += artist.joinphrase.as_deref().unwrap_or_default();
    }
    credit
}
