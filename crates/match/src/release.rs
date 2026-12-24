//! What MusicBrainz knows about a release, as far as matching needs it.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// One edition of an album.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// Its MusicBrainz ID.
    pub id: String,
    /// The MusicBrainz ID of all editions together.
    pub group: String,
    /// The title.
    pub title: String,
    /// What sets it apart, like `deluxe edition`. Often empty.
    pub comment: String,
    /// The artist, as one string.
    pub artist: String,
    /// Whether it's a normal release, and not a promotion or a bootleg.
    pub is_official: bool,
    /// When it came out, like `1997`, `1997-09` or `1997-09-22`.
    pub date: Option<String>,
    /// Where it came out, as two-letter codes. `XW` is the whole world.
    pub countries: Vec<String>,
    /// The number under the barcode.
    pub barcode: Option<String>,
    /// Who released it, and their numbers for it.
    pub labels: Vec<Label>,
    /// Its discs, or whatever else it comes on.
    pub discs: Vec<Disc>,
}

/// A label, and what it calls the release.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    /// The label's name.
    pub name: Option<String>,
    /// Its number for this release.
    pub catalog_number: Option<String>,
}

/// A CD, a record or a download.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disc {
    /// What it is, like `CD`, `12" Vinyl` or `Digital Media`.
    pub format: Option<String>,
    /// The disc's own title. Often empty.
    pub title: String,
    /// What's on it.
    pub tracks: Vec<Track>,
}

/// A track on a release.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// Its MusicBrainz ID, which belongs to this release only.
    pub id: String,
    /// The MusicBrainz ID of the recording, which other releases can share.
    pub recording: String,
    /// Its position on the disc, starting at 1.
    pub position: u32,
    /// The title.
    pub title: String,
    /// The artist, as one string.
    pub artist: String,
    /// How long it is, if anyone has entered that.
    pub length: Option<Duration>,
    /// The codes that record companies gave the recording.
    pub isrcs: Vec<String>,
}

impl Disc {
    /// Whether it's something to watch. Music libraries leave those out.
    #[must_use]
    pub fn is_video(&self) -> bool {
        let format = self.format.as_deref().unwrap_or_default();
        ["DVD", "DVD-Video", "VHS", "LaserDisc", "VCD", "SVCD"].contains(&format)
            || format.starts_with("Blu-ray")
            || format.starts_with("HD-DVD")
    }
}
