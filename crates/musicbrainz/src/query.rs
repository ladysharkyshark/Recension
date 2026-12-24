//! What to ask for.

use std::fmt::Write;
use std::time::Duration;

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
        tracks: Option<usize>,
        /// Whether the words can be in another order, or have others between
        /// them.
        loose: bool,
    },
    /// Whatever someone typed.
    Text(String),
}

impl Query {
    /// The search in the language that MusicBrainz uses.
    pub(crate) fn lucene(&self) -> String {
        match self {
            Self::Barcode(barcode) => format!("barcode:{}", quote(barcode)),
            Self::Album {
                title,
                artist,
                tracks,
                loose,
            } => {
                let value = |text: &str| if *loose { words(text) } else { quote(text) };
                let mut query = format!("release:{}", value(title));
                if let Some(artist) = artist {
                    let _ = write!(query, " AND artist:{}", value(artist));
                }
                if let Some(tracks) = tracks {
                    let _ = write!(query, " AND tracks:{tracks}");
                }
                query
            }
            // Titles and artists are both fields of a release.
            Self::Text(text) => {
                let each = text.split_whitespace().map(|word| {
                    let word = quote(word);
                    format!("(release:{word} OR artist:{word})")
                });
                each.collect::<Vec<_>>().join(" AND ")
            }
        }
    }
}

/// Only two characters have a meaning between quotes.
fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn words(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().map(quote).collect();
    format!("({})", words.join(" AND "))
}

/// Escapes a value for a URL.
pub(crate) fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            escaped.push(char::from(byte));
        } else {
            let _ = write!(escaped, "%{byte:02X}");
        }
    }
    escaped
}

/// What a CD with these tracks would say about itself: the first and last
/// track, where it ends, and where each track starts. All in 75ths of a second.
pub(crate) fn table_of_contents(lengths: &[Duration]) -> Option<String> {
    // A CD can't have more.
    if lengths.is_empty() || lengths.len() > 99 {
        return None;
    }
    // Music starts after two seconds.
    let mut start = 150;
    let mut starts = String::new();
    for length in lengths {
        let _ = write!(starts, "+{start}");
        start += (length.as_millis() * 75 + 500) / 1000;
    }
    Some(format!("1+{}+{start}{starts}", lengths.len()))
}

/// Something on MusicBrainz that someone pasted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// The ID of a release.
    Release(String),
    /// The ID of a release group, which is an album with all its editions.
    Group(String),
}

impl Link {
    /// Finds the ID in a link like `https://musicbrainz.org/release/…`. An ID
    /// alone counts as a release.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Some(id) = id(text) {
            return Some(Self::Release(id));
        }
        // Without this, links to the test server or other sites would work too.
        let (site, path) = text.split_once("musicbrainz.org/")?;
        if !["", "https://", "http://", "https://beta.", "https://www."].contains(&site) {
            return None;
        }
        let mut parts = path.split(['/', '?', '#']);
        let kind = parts.next()?;
        let id = id(parts.next()?)?;
        match kind {
            "release" => Some(Self::Release(id)),
            "release-group" => Some(Self::Group(id)),
            _ => None,
        }
    }
}

/// `text` in lowercase, if it's a UUID.
fn id(text: &str) -> Option<String> {
    let lengths = text.split('-').map(str::len);
    let is_id =
        lengths.eq([8, 4, 4, 4, 12]) && text.chars().all(|c| c == '-' || c.is_ascii_hexdigit());
    is_id.then(|| text.to_ascii_lowercase())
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
            query.lucene()
        };
        assert_eq!(
            album("The \"Heroes\" \\ LP", Some("David Bowie"), None, false),
            r#"release:"The \"Heroes\" \\ LP" AND artist:"David Bowie""#
        );
        assert_eq!(
            album("Rocky IV", None, Some(10), true),
            r#"release:("Rocky" AND "IV") AND tracks:10"#
        );
        assert_eq!(
            Query::Text("slowdive souvlaki".to_owned()).lucene(),
            r#"(release:"slowdive" OR artist:"slowdive") AND (release:"souvlaki" OR artist:"souvlaki")"#
        );
    }

    #[test]
    fn escapes_everything_with_a_meaning() {
        assert_eq!(escape("Rhymes & Life?"), "Rhymes%20%26%20Life%3F");
        assert_eq!(escape("Björk+1"), "Bj%C3%B6rk%2B1");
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
            table_of_contents(&lengths).unwrap(),
            "1+12+267257+150+22767+41887+58317+72102+91375+104652+115380+132165+143932+159870+174597"
        );
        assert_eq!(table_of_contents(&[]), None);
    }

    #[test]
    fn reads_links() {
        const ID: &str = "40e16386-c257-40b1-8346-c0cb5a5e22ac";
        let release = Some(Link::Release(ID.to_owned()));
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
        assert_eq!(Link::parse(&group), Some(Link::Group(ID.to_owned())));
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
