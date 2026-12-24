//! Reduces MusicBrainz's answers to what matters here.

use musicbrainz_api::model::{ArtistCredit, Medium, Release, Track};
use recension_match::release::{self, Artist, Disc, Label};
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
            artist: credits(release.artist_credit).0,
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
    let (artist, artist_sort, artists) = credits(release.artist_credit);
    let status = release.status.map(|status| status.as_str().to_owned());
    let mut types = Vec::new();
    let mut first_date = None;
    let mut group = String::new();
    if let Some(all) = release.release_group {
        group = all.id.to_string();
        types.extend(all.primary_type.map(|kind| kind.as_str().to_owned()));
        let others = all.secondary_types.into_iter().flatten();
        types.extend(others.map(|kind| kind.as_str().to_owned()));
        first_date = all.first_release_date.map(|date| date.to_string());
    }
    release::Release {
        id: release.id.to_string(),
        group,
        title: release.title,
        comment: release.disambiguation.unwrap_or_default(),
        artist,
        artist_sort,
        artists,
        is_official: status.as_deref() == Some("Official"),
        status,
        types,
        first_date: first_date.filter(|date| !date.is_empty()),
        date: release
            .date
            .map(|date| date.to_string())
            .filter(|date| !date.is_empty()),
        countries,
        barcode: release.barcode.filter(|barcode| !barcode.is_empty()),
        asin: release.asin,
        script: release
            .text_representation
            .and_then(|text| text.script)
            .map(|script| script.to_string()),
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
    let (artist, artist_sort, artists) = credits(track.artist_credit);
    release::Track {
        id: track.id.to_string(),
        recording,
        position: track.position.unwrap_or_default(),
        title: track.title,
        artist,
        artist_sort,
        artists,
        length: track.length,
        isrcs,
    }
}

/// Like `Simon & Garfunkel`, where ` & ` joins two artists. Then the same with names
/// for sorting, and both of them separately.
fn credits(credits: Option<Vec<ArtistCredit>>) -> (String, String, Vec<Artist>) {
    let (mut name, mut sort_name, mut artists) = (String::new(), String::new(), Vec::new());
    for credit in credits.into_iter().flatten() {
        name += &credit.name;
        name += &credit.joinphrase;
        sort_name += &credit.artist.sort_name;
        sort_name += &credit.joinphrase;
        artists.push(Artist {
            id: credit.artist.id.to_string(),
            name: credit.name,
        });
    }
    (name, sort_name, artists)
}
