//! What to ask for.

use std::time::Duration;

use musicbrainz_api::ids::{Mbid, Toc};
use musicbrainz_api::model::{Release, ReleaseGroup};
use musicbrainz_api::query::ReleaseQuery;

/// A search for releases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query {
    /// The number under the barcode.
    Barcode(String),
    /// An album title, the artist if known, and the number of tracks if there's
    /// nothing better.
    Album {
        /// The title.
        title: String,
        /// The artist.
        artist: Option<String>,
        /// How many tracks there are.
        tracks: Option<u32>,
        /// Whether the words can be in another order, or have others between
        /// them.
        loose: bool,
    },
    /// Whatever someone typed.
    Text(String),
}

impl Query {
    pub(crate) fn release_query(&self) -> ReleaseQuery {
        match self {
            Self::Barcode(barcode) => ReleaseQuery::new().barcode(barcode),
            Self::Album {
                title,
                artist,
                tracks,
                loose,
            } => {
                let parts = |text: &'_ str| -> Vec<String> {
                    if *loose {
                        text.split_whitespace().map(str::to_owned).collect()
                    } else {
                        vec![text.to_owned()]
                    }
                };
                let mut query = ReleaseQuery::new();
                for part in parts(title) {
                    query = query.release(&part);
                }
                for part in artist.iter().flat_map(|artist| parts(artist)) {
                    query = query.artist(&part);
                }
                if let Some(tracks) = tracks {
                    query = query.tracks(*tracks);
                }
                query
            }
            // Titles and artists are both fields of a release.
            Self::Text(text) => text
                .split_whitespace()
                .fold(ReleaseQuery::new(), |query, word| {
                    query.group(ReleaseQuery::new().release(word).or().artist(word))
                }),
        }
    }
}

/// What a CD with tracks of these lengths would say about itself: where each one
/// starts, in 75ths of a second. `None` if there can't be such a CD.
pub(crate) fn table_of_contents(lengths: &[Duration]) -> Option<Toc> {
    // Music starts after two seconds.
    let mut start = 150;
    let mut starts = Vec::new();
    for length in lengths {
        starts.push(start);
        start += u32::try_from((length.as_millis() * 75 + 500) / 1000).ok()?;
    }
    Toc::new(1, start, starts).ok()
}

/// Something on MusicBrainz that someone pasted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// A release.
    Release(Mbid<Release>),
    /// A release group, which is an album with all its editions.
    Group(Mbid<ReleaseGroup>),
}

impl Link {
    /// Finds the ID in a link like `https://musicbrainz.org/release/…`. An ID
    /// alone counts as a release.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Ok(id) = text.parse() {
            return Some(Self::Release(id));
        }
        // Without this, links to the test server or other sites would work too.
        let (site, path) = text.split_once("musicbrainz.org/")?;
        if !["", "https://", "http://", "https://beta.", "https://www."].contains(&site) {
            return None;
        }
        let mut parts = path.split(['/', '?', '#']);
        let (kind, id) = (parts.next()?, parts.next()?);
        match kind {
            "release" => id.parse().ok().map(Self::Release),
            "release-group" => id.parse().ok().map(Self::Group),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_searches() {
        let album = |title: &str, artist: Option<&str>, tracks, loose| {
            let query = Query::Album {
                title: title.to_owned(),
                artist: artist.map(str::to_owned),
                tracks,
                loose,
            };
            query.release_query().to_lucene()
        };
        assert_eq!(
            album("The \"Heroes\" \\ LP", Some("David Bowie"), None, false),
            r#"release:"The \"Heroes\" \\ LP" AND artist:"David Bowie""#
        );
        assert_eq!(
            album("Rocky IV", None, Some(10), true),
            r#"release:"Rocky" AND release:"IV" AND tracks:10"#
        );
        assert_eq!(
            Query::Text("slowdive souvlaki".to_owned())
                .release_query()
                .to_lucene(),
            r#"(release:"slowdive" OR artist:"slowdive") AND (release:"souvlaki" OR artist:"souvlaki")"#
        );
    }

    /// The example from MusicBrainz's documentation.
    #[test]
    fn writes_a_table_of_contents() {
        let starts = [
            150u64, 22767, 41887, 58317, 72102, 91375, 104652, 115380, 132165, 143932, 159870,
            174597, 267257,
        ];
        let lengths: Vec<_> = starts
            .windows(2)
            .map(|pair| Duration::from_secs(pair[1] - pair[0]) / 75)
            .collect();
        assert_eq!(
            table_of_contents(&lengths).unwrap().to_string(),
            "1 12 267257 150 22767 41887 58317 72102 91375 104652 115380 132165 143932 159870 174597"
        );
        assert_eq!(table_of_contents(&[]), None);
    }

    #[test]
    fn reads_links() {
        const ID: &str = "40e16386-c257-40b1-8346-c0cb5a5e22ac";
        let release = Some(Link::Release(ID.parse().unwrap()));
        assert_eq!(Link::parse(ID), release);
        assert_eq!(Link::parse(&format!(" {} ", ID.to_uppercase())), release);
        for link in [
            format!("https://musicbrainz.org/release/{ID}"),
            format!("musicbrainz.org/release/{ID}/cover-art"),
            format!("https://beta.musicbrainz.org/release/{ID}?x=y#z"),
        ] {
            assert_eq!(Link::parse(&link), release, "{link}");
        }
        let group = format!("https://musicbrainz.org/release-group/{ID}");
        assert_eq!(Link::parse(&group), Some(Link::Group(ID.parse().unwrap())));
        for other in [
            format!("https://musicbrainz.org/artist/{ID}"),
            format!("https://evil.example/?musicbrainz.org/release/{ID}"),
            "https://musicbrainz.org/release/40e16386".to_owned(),
            String::new(),
        ] {
            assert_eq!(Link::parse(&other), None, "{other}");
        }
    }
}
