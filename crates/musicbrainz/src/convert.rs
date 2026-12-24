//! Reduces MusicBrainz's answers to what matters here.

use musicbrainz_api::model::{ArtistCredit, Medium, Release, Track};
use recension_match::release::{self, Disc, Label};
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

impl From<Release> for Found {
    fn from(release: Release) -> Self {
        let media = release.media.into_iter().flatten();
        Self {
            id: release.id.to_string(),
            group: release
                .release_group
                .map(|group| group.id.to_string())
                .unwrap_or_default(),
            title: release.title,
            artist: credit(release.artist_credit),
            tracks: media.map(|medium| medium.track_count as usize).sum(),
        }
    }
}

pub(crate) fn release(release: Release) -> release::Release {
    let events = release.release_events.into_iter().flatten();
    let mut countries: Vec<_> = events
        .filter_map(|event| event.area?.iso_3166_1_codes)
        .flatten()
        .map(|code| code.to_string())
        .collect();
    if let Some(country) = release.country.map(|code| code.to_string())
        && !countries.contains(&country)
    {
        countries.push(country);
    }
    let labels = release.label_info.into_iter().flatten();
    release::Release {
        id: release.id.to_string(),
        group: release
            .release_group
            .map(|group| group.id.to_string())
            .unwrap_or_default(),
        title: release.title,
        comment: release.disambiguation.unwrap_or_default(),
        artist: credit(release.artist_credit),
        is_official: release
            .status
            .is_some_and(|status| status.as_str() == "Official"),
        date: release
            .date
            .map(|date| date.to_string())
            .filter(|date| !date.is_empty()),
        countries,
        barcode: release.barcode.filter(|barcode| !barcode.is_empty()),
        labels: labels
            .map(|info| Label {
                name: info.label.map(|label| label.name),
                catalog_number: info.catalog_number,
            })
            .collect(),
        discs: release.media.into_iter().flatten().map(disc).collect(),
    }
}

/// Leaves out the hidden track before the first one, because rips rarely have it.
fn disc(medium: Medium) -> Disc {
    let tracks = medium.tracks.into_iter().flatten();
    Disc {
        format: medium.format.map(|format| format.as_str().to_owned()),
        title: medium.title.unwrap_or_default(),
        tracks: tracks.map(track).collect(),
    }
}

fn track(track: Track) -> release::Track {
    let (recording, isrcs) = track
        .recording
        .map(|recording| {
            let isrcs = recording.isrcs.into_iter().flatten();
            let isrcs = isrcs.map(|isrc| isrc.to_string()).collect();
            (recording.id.to_string(), isrcs)
        })
        .unwrap_or_default();
    release::Track {
        id: track.id.to_string(),
        recording,
        position: track.position.unwrap_or_default(),
        title: track.title,
        artist: credit(track.artist_credit),
        length: track.length,
        isrcs,
    }
}

/// Like `Simon & Garfunkel`, where ` & ` joins two artists.
fn credit(artists: Option<Vec<ArtistCredit>>) -> String {
    let mut credit = String::new();
    for artist in artists.into_iter().flatten() {
        credit += &artist.name;
        credit += &artist.joinphrase;
    }
    credit
}
