//! The tags that a release has for a song.
//!
//! They are the same ones that [Picard writes][picard] without any plugins or changed
//! settings, and those from [`credits`].
//!
//! [picard]: https://picard-docs.musicbrainz.org/en/appendices/tag_mapping.html

use recension_core::tags::Tags;

use crate::compare::Place;
use crate::credits::{self, Credits};
use crate::release::{Artist, Release};

/// The MusicBrainz ID of "Various Artists".
const VARIOUS_ARTISTS: &str = "89ad4ac3-39f7-470e-963a-56509c546377";

/// Our name for a tag, and an older one for the same thing. Players could show either
/// one, so both can't say something different.
const OLDER_NAMES: &[(&str, &str)] = &[
    ("ALBUMARTIST", "ALBUM ARTIST"),
    ("DATE", "YEAR"),
    ("RELEASETYPE", "MEDIATYPE"),
];

/// A tag and its values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// The name, such as `TITLE`.
    pub name: &'static str,
    /// The values. There's always at least one.
    pub values: Vec<String>,
}

/// A tag that has other values than before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The name, such as `TITLE`.
    pub name: &'static str,
    /// What the file says. Empty if the tag is new.
    pub now: Vec<String>,
    /// What the release says. Empty if the tag goes, because it's [`outdated`].
    pub after: Vec<String>,
}

/// What `release` and its `credits` say about the track at `place`. Whatever they
/// don't know is left out.
///
/// # Panics
///
/// If there's no such track.
#[must_use]
pub fn fields(release: &Release, credits: &Credits, place: Place) -> Vec<Field> {
    let disc = &release.discs[place.disc];
    let track = &disc.tracks[place.track];
    // Tracks can leave this out if it's the same as for the release.
    let (artist, artist_sort, artists) = if track.artist.is_empty() {
        (&release.artist, &release.artist_sort, &release.artists)
    } else {
        (&track.artist, &track.artist_sort, &track.artists)
    };
    let one = |value: &str| vec![value.to_owned()];
    let maybe = |value: &Option<String>| value.iter().cloned().collect::<Vec<_>>();
    let names = |all: &[Artist]| all.iter().map(|artist| artist.name.clone()).collect();
    let ids = |all: &[Artist]| all.iter().map(|artist| artist.id.clone()).collect();
    let lowercase = |value: &String| value.to_lowercase();
    let labels = release.labels.iter();
    let label_names = labels.clone().filter_map(|label| label.name.clone());
    let catalog_numbers = labels.filter_map(|label| label.catalog_number.clone());
    let discs = one(&release.discs.len().to_string());
    let tracks = one(&disc.tracks.len().to_string());
    let year = release.first_date.as_deref().and_then(|date| date.get(..4));
    let is_compilation = release
        .artists
        .iter()
        .any(|artist| artist.id == VARIOUS_ARTISTS);

    let fields = [
        ("TITLE", one(&track.title)),
        ("ARTIST", one(artist)),
        ("ARTISTS", names(artists)),
        ("ARTISTSORT", one(artist_sort)),
        ("ALBUM", one(&release.title)),
        ("ALBUMARTIST", one(&release.artist)),
        ("ALBUMARTISTS", names(&release.artists)),
        ("ALBUMARTISTSORT", one(&release.artist_sort)),
        ("TRACKNUMBER", one(&track.position.to_string())),
        ("TRACKTOTAL", tracks.clone()),
        ("TOTALTRACKS", tracks),
        ("DISCNUMBER", one(&(place.disc + 1).to_string())),
        ("DISCTOTAL", discs.clone()),
        ("TOTALDISCS", discs),
        ("DISCSUBTITLE", one(&disc.title)),
        ("DATE", maybe(&release.date)),
        ("ORIGINALDATE", maybe(&release.first_date)),
        ("ORIGINALYEAR", one(year.unwrap_or_default())),
        ("COMPILATION", one(if is_compilation { "1" } else { "" })),
        ("MEDIA", maybe(&disc.format)),
        ("LABEL", unique(label_names)),
        ("CATALOGNUMBER", unique(catalog_numbers)),
        ("BARCODE", maybe(&release.barcode)),
        ("ASIN", maybe(&release.asin)),
        ("ISRC", track.isrcs.clone()),
        (
            "RELEASECOUNTRY",
            release.countries.iter().take(1).cloned().collect(),
        ),
        (
            "RELEASESTATUS",
            release.status.iter().map(lowercase).collect(),
        ),
        ("RELEASETYPE", release.types.iter().map(lowercase).collect()),
        ("SCRIPT", maybe(&release.script)),
        ("MUSICBRAINZ_ALBUMID", one(&release.id)),
        ("MUSICBRAINZ_ALBUMARTISTID", ids(&release.artists)),
        ("MUSICBRAINZ_ARTISTID", ids(artists)),
        ("MUSICBRAINZ_RELEASEGROUPID", one(&release.group)),
        // It's called that for historical reasons.
        ("MUSICBRAINZ_TRACKID", one(&track.recording)),
        ("MUSICBRAINZ_RELEASETRACKID", one(&track.id)),
    ];
    let fields = fields.into_iter();
    let fields = fields.chain(credits::fields(credits, release, place));
    let fields = fields.map(|(name, mut values)| {
        values.retain(|value| !value.is_empty());
        Field { name, values }
    });
    fields.filter(|field| !field.values.is_empty()).collect()
}

/// In the order they first appear.
fn unique(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut unique = Vec::new();
    for value in values {
        if !unique.contains(&value) {
            unique.push(value);
        }
    }
    unique
}

/// Older names for the same things as `fields`, except for those that `is_kept` names.
pub fn outdated(
    fields: &[Field],
    is_kept: impl Fn(&str) -> bool,
) -> impl Iterator<Item = &'static str> {
    let has = move |name| fields.iter().any(|field| field.name == name) && !is_kept(name);
    let names = OLDER_NAMES.iter().filter(move |(ours, _)| has(ours));
    names.map(|&(_, older)| older)
}

/// The fields that `tags` has other values for, and the tags that are [`outdated`] then.
/// This includes changes to those that `is_kept` names.
#[must_use]
pub fn changes(tags: &Tags, fields: &[Field], is_kept: impl Fn(&str) -> bool) -> Vec<Change> {
    let change = |name, after| Change {
        name,
        now: tags.named(name).map(str::to_owned).collect(),
        after,
    };
    let new = fields
        .iter()
        .map(|field| change(field.name, field.values.clone()));
    let old = outdated(fields, is_kept).map(|name| change(name, Vec::new()));
    new.chain(old)
        .filter(|change| change.now != change.after)
        .collect()
}

/// Puts the fields into `tags`, and removes what's [`outdated`] then, except for those
/// that `is_kept` names. Everything else that the release says nothing about stays.
pub fn apply(tags: &mut Tags, fields: &[Field], is_kept: impl Fn(&str) -> bool) {
    for field in fields.iter().filter(|field| !is_kept(field.name)) {
        tags.set(field.name, field.values.iter().map(String::as_str));
    }
    for name in outdated(fields, &is_kept).filter(|name| !is_kept(name)) {
        tags.set(name, [""; 0]);
    }
}
