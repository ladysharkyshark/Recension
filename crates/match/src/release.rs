//! What MusicBrainz knows about a release, as far as matching needs it.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// One edition of an album.
///
/// Some releases were saved when this had fewer fields. Those are empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
    /// The artist as it should be sorted, like `Eno, Brian`.
    pub artist_sort: String,
    /// Everyone who's part of [`artist`](Self::artist).
    pub artists: Vec<Artist>,
    /// Whether it's a normal release, and not a promotion or a bootleg.
    pub is_official: bool,
    /// What kind of release it is, like `Official` or `Bootleg`.
    pub status: Option<String>,
    /// What all editions are, like `Album` and `Live`.
    pub types: Vec<String>,
    /// When the first edition came out.
    pub first_date: Option<String>,
    /// When it came out, like `1997`, `1997-09` or `1997-09-22`.
    pub date: Option<String>,
    /// Where it came out, as two-letter codes. `XW` is the whole world.
    pub countries: Vec<String>,
    /// The number under the barcode.
    pub barcode: Option<String>,
    /// Amazon's number for it.
    pub asin: Option<String>,
    /// How the titles are written, like `Latn`.
    pub script: Option<String>,
    /// Who released it, and their numbers for it.
    pub labels: Vec<Label>,
    /// Its discs, or whatever else it comes on.
    pub discs: Vec<Disc>,
}

/// A person or a band.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artist {
    /// Their MusicBrainz ID.
    pub id: String,
    /// Their name on this release or track.
    pub name: String,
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
#[serde(default)]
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
    /// The artist as it should be sorted.
    pub artist_sort: String,
    /// Everyone who's part of [`artist`](Self::artist).
    pub artists: Vec<Artist>,
    /// How long it is, if anyone has entered that.
    pub length: Option<Duration>,
    /// The codes that record companies gave the recording.
    pub isrcs: Vec<String>,
}

impl Release {
    /// What it came on, like `CD` or `2×CD + DVD`.
    #[must_use]
    pub fn formats(&self) -> String {
        let formats = self
            .discs
            .iter()
            .map(|disc| disc.format.as_deref().unwrap_or("unknown medium"));
        let mut counted: Vec<(&str, usize)> = Vec::new();
        for format in formats {
            match counted.iter_mut().find(|(known, _)| *known == format) {
                Some((_, count)) => *count += 1,
                None => counted.push((format, 1)),
            }
        }
        let texts = counted.into_iter().map(|(format, count)| match count {
            1 => format.to_owned(),
            _ => format!("{count}×{format}"),
        });
        texts.collect::<Vec<_>>().join(" + ")
    }

    /// What distinguishes it from others, like `1997-09-22, GB, CD, One Little
    /// Indian TPLP 71 CD`.
    #[must_use]
    pub fn details(&self) -> String {
        let labels = self.labels.iter().map(|label| {
            let parts = [&label.name, &label.catalog_number];
            let parts: Vec<_> = parts.into_iter().flatten().map(String::as_str).collect();
            parts.join(" ")
        });
        let details = [
            self.date.clone().unwrap_or_default(),
            self.countries.join(" "),
            self.formats(),
        ];
        let details = details.into_iter().chain(labels);
        let details = details.chain([self.comment.clone()]);
        let details: Vec<_> = details.filter(|text| !text.is_empty()).collect();
        details.join(", ")
    }

    /// Its page on MusicBrainz.
    #[must_use]
    pub fn url(&self) -> String {
        format!("https://musicbrainz.org/release/{}", self.id)
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_formats() {
        let release = |formats: &[Option<&str>]| {
            let discs = formats.iter().map(|format| Disc {
                format: format.map(str::to_owned),
                ..Disc::default()
            });
            Release {
                discs: discs.collect(),
                ..Release::default()
            }
        };
        assert_eq!(release(&[Some("CD")]).formats(), "CD");
        let set = release(&[Some("CD"), Some("DVD"), Some("CD"), None]);
        assert_eq!(set.formats(), "2×CD + DVD + unknown medium");
        assert_eq!(release(&[]).formats(), "");
    }
}
