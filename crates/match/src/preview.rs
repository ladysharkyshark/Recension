//! What choosing a release would mean for the files.

use std::time::Duration;

use crate::compare::{Comparison, Pair, Place};
use crate::files::Files;
use crate::release::Release;

/// A tag of the whole album that a release has another value for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagChange {
    /// What it's called.
    pub name: &'static str,
    /// What the files say.
    pub now: Option<String>,
    /// What the release says.
    pub after: String,
}

/// A track of a release, a file, or both beside each other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Where the track is, like `07`, or `2-07` if there are several discs.
    pub position: Option<String>,
    /// The track's title, or the song's if there's no track.
    pub title: String,
    /// What the file says instead, if that's something else.
    pub other_title: Option<String>,
    /// How long the file is, or the track if there's no file.
    pub length: Option<Duration>,
    /// How far apart the lengths are, if both are known.
    pub difference: Option<Duration>,
    /// Whether one of them doesn't exist.
    pub gap: Option<Gap>,
}

/// What's missing in a [`Line`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// There's no file for the track.
    NoFile,
    /// The release doesn't have this song.
    NoTrack,
}

/// The tags that `release` has another value for. What it doesn't know stays.
#[must_use]
pub fn tag_changes(files: &Files, release: &Release) -> Vec<TagChange> {
    let join = |values: Vec<&str>| values.join("; ");
    let labels = release.labels.iter();
    let names = labels.clone().filter_map(|label| label.name.as_deref());
    let numbers = labels.filter_map(|label| label.catalog_number.as_deref());
    let rows = [
        ("Title", &files.title, release.title.clone()),
        ("Album artist", &files.artist, release.artist.clone()),
        (
            "Date",
            &files.date,
            release.date.clone().unwrap_or_default(),
        ),
        ("Label", &files.label, join(names.collect())),
        (
            "Catalogue number",
            &files.catalog_number,
            join(numbers.collect()),
        ),
        (
            "Barcode",
            &files.barcode,
            release.barcode.clone().unwrap_or_default(),
        ),
        ("Medium", &files.media, release.formats()),
        (
            "Country",
            &files.country,
            release.countries.first().cloned().unwrap_or_default(),
        ),
        ("Release ID", &files.release, release.id.clone()),
    ];
    let changes = rows
        .into_iter()
        .filter(|(_, now, after)| !after.is_empty() && now.as_ref() != Some(after));
    changes
        .map(|(name, now, after)| TagChange {
            name,
            now: now.clone(),
            after,
        })
        .collect()
}

/// The tracks of `release` beside the files, and then the files it doesn't have.
///
/// # Panics
///
/// If the comparison is about something else.
#[must_use]
pub fn lines(files: &Files, release: &Release, comparison: &Comparison) -> Vec<Line> {
    let track = |place: Place| &release.discs[place.disc].tracks[place.track];
    let position = |place: Place| {
        let number = track(place).position;
        Some(if release.discs.len() > 1 {
            format!("{}-{number:02}", place.disc + 1)
        } else {
            format!("{number:02}")
        })
    };
    let pairs = comparison.pairs.iter().map(|pair: &Pair| {
        let (song, title) = (&files.songs[pair.song], &track(pair.track).title);
        let line = Line {
            position: position(pair.track),
            title: title.clone(),
            other_title: (song.title != *title).then(|| song.title.clone()),
            length: Some(song.length),
            difference: pair.difference,
            gap: None,
        };
        (pair.track, line)
    });
    let missing = comparison.missing.iter().map(|&place| {
        let line = Line {
            position: position(place),
            title: track(place).title.clone(),
            other_title: None,
            length: track(place).length,
            difference: None,
            gap: Some(Gap::NoFile),
        };
        (place, line)
    });
    let mut tracks: Vec<_> = pairs.chain(missing).collect();
    tracks.sort_by_key(|(place, _)| *place);
    let extra = comparison.extra.iter().map(|&song| Line {
        position: None,
        title: files.songs[song].title.clone(),
        other_title: None,
        length: Some(files.songs[song].length),
        difference: None,
        gap: Some(Gap::NoTrack),
    });
    tracks
        .into_iter()
        .map(|(_, line)| line)
        .chain(extra)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Song;
    use crate::release::{Disc, Label, Track};

    fn release(discs: &[&[&str]]) -> Release {
        let disc = |titles: &&[&str]| Disc {
            format: Some("CD".to_owned()),
            tracks: (1..)
                .zip(*titles)
                .map(|(position, title)| Track {
                    position,
                    title: (*title).to_owned(),
                    length: Some(Duration::from_secs(200)),
                    ..Track::default()
                })
                .collect(),
            ..Disc::default()
        };
        Release {
            id: "new".to_owned(),
            title: "Souvlaki".to_owned(),
            discs: discs.iter().map(disc).collect(),
            ..Release::default()
        }
    }

    fn files(titles: &[&str]) -> Files {
        let songs = titles.iter().map(|title| Song {
            title: (*title).to_owned(),
            length: Duration::from_secs(201),
            ..Song::default()
        });
        Files {
            songs: songs.collect(),
            title: Some("Souvlaki".to_owned()),
            ..Files::default()
        }
    }

    #[test]
    fn only_shows_tags_that_change() {
        let files = Files {
            release: Some("old".to_owned()),
            barcode: Some("123".to_owned()),
            ..files(&[])
        };
        let label = |name: &str| Label {
            name: Some(name.to_owned()),
            catalog_number: None,
        };
        let release = Release {
            labels: vec![label("Creation"), label("SBK")],
            ..release(&[&["Alison"]])
        };
        let changes = tag_changes(&files, &release);
        let changes: Vec<_> = changes
            .iter()
            .map(|change| (change.name, change.now.as_deref(), &*change.after))
            .collect();
        assert_eq!(
            changes,
            [
                ("Label", None, "Creation; SBK"),
                ("Medium", None, "CD"),
                ("Release ID", Some("old"), "new"),
            ]
        );
    }

    #[test]
    fn puts_everything_in_the_order_of_the_release() {
        let files = files(&["Sing", "alison", "Something else entirely, for 9 minutes"]);
        let release = release(&[&["Alison", "Machine Gun"], &["Sing"]]);
        let comparison = Comparison::new(&files, &release);
        let lines = lines(&files, &release, &comparison);
        let short: Vec<_> = lines
            .iter()
            .map(|line| (line.position.as_deref(), &*line.title, line.gap))
            .collect();
        let extra = "Something else entirely, for 9 minutes";
        assert_eq!(short[0], (Some("1-01"), "Alison", None));
        assert_eq!(short[2], (Some("2-01"), "Sing", None));
        assert_eq!(lines[0].other_title.as_deref(), Some("alison"));
        assert_eq!(lines[2].other_title, None);
        assert_eq!(lines[2].difference, Some(Duration::from_secs(1)));
        // The lengths fit, so it could still be the same song.
        if short.len() == 4 {
            assert_eq!(short[1], (Some("1-02"), "Machine Gun", Some(Gap::NoFile)));
            assert_eq!(short[3], (None, extra, Some(Gap::NoTrack)));
        } else {
            assert_eq!(lines[1].other_title.as_deref(), Some(extra));
        }
    }
}
