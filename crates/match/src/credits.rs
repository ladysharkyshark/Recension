//! Who made the songs of a release, and what kind of music it is.
//!
//! The tags are the ones that [Picard writes][picard]. In two ways there are more:
//! recording and mastering engineers count as engineers, and genres are on.
//!
//! [picard]: https://picard-docs.musicbrainz.org/en/appendices/tag_mapping.html

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::compare::Place;
use crate::release::Release;

/// More than this says little about a song.
const MOST_GENRES: usize = 5;

/// Everything about a release that isn't needed for finding it. MusicBrainz only
/// tells for one release at a time, so it's apart from [`Release`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credits {
    /// What's true for all of its songs.
    pub release: About,
    /// The genres of its artists. They only count if there are no others.
    pub artist_genres: Vec<Genre>,
    /// What's true for one song, by the ID of the track.
    pub tracks: BTreeMap<String, About>,
}

/// What's known about a song, or about all of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    /// The genres.
    pub genres: Vec<Genre>,
    /// Who did something.
    pub people: Vec<Person>,
    /// The compositions that can be heard.
    pub works: Vec<Work>,
    /// Addresses of the licenses that it's under.
    pub licenses: Vec<String>,
}

/// A genre that people voted for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Genre {
    /// The name, in lowercase.
    pub name: String,
    /// How many votes there are, minus those against it.
    pub votes: i32,
}

/// Someone who did something.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// The name they're credited with.
    pub name: String,
    /// The name for sorting, like `Eno, Brian`.
    pub sort_name: String,
    /// What they did, as MusicBrainz calls it, like `instrument` or `mix`.
    pub role: String,
    /// More about that, like `guest` and `guitar`.
    pub details: Vec<String>,
}

/// A composition.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    /// Its MusicBrainz ID.
    pub id: String,
    /// The title.
    pub title: String,
    /// The languages of its lyrics, like `eng`.
    pub languages: Vec<String>,
    /// Whether the song leaves out the lyrics.
    pub is_instrumental: bool,
    /// Who wrote it.
    pub people: Vec<Person>,
}

/// The tags for the track at `place`.
pub(crate) fn fields(
    credits: &Credits,
    release: &Release,
    place: Place,
) -> Vec<(&'static str, Vec<String>)> {
    let nothing = About::default();
    let track = &release.discs[place.disc].tracks[place.track];
    let track = credits.tracks.get(&track.id).unwrap_or(&nothing);

    let mut fields = Fields(Vec::new());
    for name in genres(credits, track) {
        fields.add("GENRE", &name);
    }
    for person in credits.release.people.iter().chain(&track.people) {
        fields.add_person(person, place.disc);
    }
    for work in credits.release.works.iter().chain(&track.works) {
        fields.add("WORK", &work.title);
        fields.add("MUSICBRAINZ_WORKID", &work.id);
        if work.is_instrumental {
            // The code for things without a language.
            fields.add("LANGUAGE", "zxx");
        } else {
            for language in &work.languages {
                fields.add("LANGUAGE", language);
            }
        }
        for person in &work.people {
            let wrote_lyrics = matches!(person.role.as_str(), "lyricist" | "librettist");
            if !(work.is_instrumental && wrote_lyrics) {
                fields.add_person(person, place.disc);
            }
        }
    }
    for license in credits.release.licenses.iter().chain(&track.licenses) {
        fields.add("LICENSE", license);
    }
    fields.0
}

/// Tags and their values, without any twice.
struct Fields(Vec<(&'static str, Vec<String>)>);

impl Fields {
    fn add(&mut self, name: &'static str, value: &str) {
        match self.0.iter_mut().find(|(known, _)| *known == name) {
            Some((_, values)) if values.iter().any(|known| known == value) => {}
            Some((_, values)) => values.push(value.to_owned()),
            None => self.0.push((name, vec![value.to_owned()])),
        }
    }

    fn add_person(&mut self, person: &Person, disc: usize) {
        let name = &person.name;
        let tag = match person.role.as_str() {
            "arranger" | "instrument arranger" | "orchestrator" | "vocal arranger" => "ARRANGER",
            "audio" | "engineer" | "live sound" | "mastering" | "recording" | "sound" => "ENGINEER",
            "composer" => {
                self.add("COMPOSERSORT", &person.sort_name);
                "COMPOSER"
            }
            "conductor" => "CONDUCTOR",
            "audio director" | "video director" => "DIRECTOR",
            "librettist" | "lyricist" => "LYRICIST",
            "mix" => "MIXER",
            "mix-DJ" => {
                // Every disc of a compilation can have someone else.
                let mut discs = person
                    .details
                    .iter()
                    .filter_map(|detail| detail.strip_prefix("medium "))
                    .peekable();
                let this = (disc + 1).to_string();
                if discs.peek().is_some() && !discs.any(|disc| disc == this) {
                    return;
                }
                "DJMIXER"
            }
            "producer" => "PRODUCER",
            "remixer" => "REMIXER",
            "writer" => "WRITER",
            "chorus master" | "concertmaster" => {
                return self.add("PERFORMER", &format!("{name} ({})", person.role));
            }
            "performing orchestra" => {
                return self.add("PERFORMER", &format!("{name} (orchestra)"));
            }
            "instrument" | "performer" | "vocal" => {
                let value = match part(person) {
                    part if part.is_empty() => name.clone(),
                    part => format!("{name} ({part})"),
                };
                return self.add("PERFORMER", &value);
            }
            _ => return,
        };
        self.add(tag, name);
    }
}

/// What someone played or sang, like `guest guitar and piano`.
fn part(person: &Person) -> String {
    let is_kind = |detail: &&str| ["additional", "guest", "minor", "solo"].contains(detail);
    let details = person.details.iter().map(String::as_str);
    let (mut words, mut parts): (Vec<_>, Vec<_>) = details.partition(is_kind);
    if parts.is_empty() {
        match person.role.as_str() {
            "instrument" => parts.push("instruments"),
            "vocal" => parts.push("vocals"),
            _ => {}
        }
    }
    let last = parts.pop();
    let others = parts.join(", ");
    if !others.is_empty() {
        words.extend([&others, "and"]);
    }
    words.extend(last);
    words.join(" ")
}

/// The ones with the most votes, starting with the best. Many players only show the
/// first.
fn genres(credits: &Credits, track: &About) -> Vec<String> {
    let mut votes: BTreeMap<&str, i32> = BTreeMap::new();
    for genre in credits.release.genres.iter().chain(&track.genres) {
        *votes.entry(&genre.name).or_default() += genre.votes;
    }
    votes.retain(|_, votes| *votes > 0);
    if votes.is_empty() {
        for genre in credits.artist_genres.iter().filter(|genre| genre.votes > 0) {
            *votes.entry(&genre.name).or_default() += genre.votes;
        }
    }
    let mut genres: Vec<_> = votes.into_iter().collect();
    // This keeps the alphabetical order for those with equally many.
    genres.sort_by_key(|&(_, votes)| -votes);
    let names = genres.into_iter().take(MOST_GENRES);
    names.map(|(name, _)| capitalized(name)).collect()
}

/// Turns `r&b` into `R&B` and `children's music` into `Children's Music`.
fn capitalized(name: &str) -> String {
    let mut is_start = true;
    let mut capitalized = String::with_capacity(name.len());
    for c in name.chars() {
        if is_start {
            capitalized.extend(c.to_uppercase());
        } else {
            capitalized.push(c);
        }
        is_start = !c.is_alphanumeric() && !matches!(c, '\'' | '’');
    }
    capitalized
}
