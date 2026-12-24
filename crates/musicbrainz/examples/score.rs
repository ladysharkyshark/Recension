//! Hides the release IDs of albums, and checks how often they're found again.
//!
//! `score ALBUMS.json ANSWERS`, where `ANSWERS` is a folder with what MusicBrainz
//! knows about each album. The scripts that collect both aren't in this repository.
//! With `--dump` it prints every comparison instead, one JSON object per album.

use std::collections::BTreeMap;
use std::error::Error;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use std::{env, fs};

use recension_match::compare::Pair;
use recension_match::files::Song;
use recension_match::{Files, Preferences, Release, pick};
use recension_musicbrainz::api::ClientBuilder;
use recension_musicbrainz::api::config::{Contact, Throttle, Timeouts, UserAgent};
use recension_musicbrainz::api::transport::{
    BlockingTransport, Headers, HttpRequest, RawResponse, TransportError,
};
use recension_musicbrainz::{Cache, Client};
use serde_json::{Value, json};

/// Answers every request with this.
struct Always(Vec<u8>);

impl BlockingTransport for Always {
    fn send(&self, _: HttpRequest, _: &Timeouts, _: usize) -> Result<RawResponse, TransportError> {
        Ok(RawResponse::new(200, Headers::new(), self.0.clone()))
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let (dump, paths): (Vec<_>, Vec<_>) = args.iter().partition(|arg| *arg == "--dump");
    let [albums, answers] = &paths[..] else {
        return Err("usage: score [--dump] ALBUMS.json ANSWERS".into());
    };
    let albums: Vec<Value> = serde_json::from_slice(&fs::read(albums)?)?;
    let mut albums: BTreeMap<&str, &Value> = albums
        .iter()
        .filter_map(|album| Some((album["key"].as_str()?, album)))
        .collect();

    let mut verdicts: BTreeMap<String, [usize; 2]> = BTreeMap::new();
    let mut total = [0, 0];
    let mut files: Vec<_> = fs::read_dir(answers)?.collect::<Result<_, _>>()?;
    files.sort_by_key(fs::DirEntry::file_name);
    for file in files {
        let answer: Value = serde_json::from_slice(&fs::read(file.path())?)?;
        let Some(album) = answer["key"].as_str().and_then(|key| albums.remove(key)) else {
            continue;
        };
        let truth = answer["truth"]["id"].as_str().or(album["id"].as_str());
        let editions = editions(&answer)?;
        let files = files_of(album);
        if !dump.is_empty() {
            println!("{}", dumped(&files, &editions, truth));
            continue;
        }
        let knows_truth = editions.iter().any(|edition| Some(&*edition.id) == truth);
        let matches = pick(&files, editions, &Preferences::default());
        let best = matches.candidates.first();
        let is_right = best.is_some_and(|best| Some(&*best.release.id) == truth);
        let group = match (truth, knows_truth) {
            (Some(_), true) => "known release",
            (Some(_), false) => "found another album",
            (None, _) => "no release ID",
        };
        let entry = format!("{group}, {}", matches.verdict.name());
        verdicts.entry(entry).or_default()[usize::from(is_right)] += 1;
        if knows_truth {
            total[usize::from(is_right)] += 1;
        }
    }
    if !dump.is_empty() {
        return Ok(());
    }
    for (verdict, [wrong, right]) in verdicts {
        println!("{verdict}: {right} right, {wrong} other");
    }
    println!("right edition: {} of {}", total[1], total[0] + total[1]);
    Ok(())
}

/// Reads the saved editions in the same way as new ones.
fn editions(answer: &Value) -> Result<Vec<Release>, Box<dyn Error>> {
    let releases = answer["editions"].as_array().cloned().unwrap_or_default();
    let page = json!({
        "release-count": releases.len(),
        "release-offset": 0,
        "releases": releases,
    });
    let user_agent = UserAgent::new("test", "0", Contact::url("https://example.com"))?;
    let api = ClientBuilder::blocking()
        .user_agent(user_agent)
        .transport(Always(serde_json::to_vec(&page)?))
        // This never gets to the real one.
        .throttle(Throttle::disabled())
        .i_have_permission_to_exceed_rate_limit()
        .build()?;
    let client = Client {
        api,
        cache: Cache::in_memory()?,
        refresh: false,
        cancel: &AtomicBool::new(false),
    };
    Ok(client.editions("99999999-0000-4000-8000-000000000000".parse()?)?)
}

/// Whatever a download usually has. Label, medium and country usually come from
/// MusicBrainz, so they would give the release away.
fn files_of(album: &Value) -> Files {
    let text = |name: &str| {
        let text = album[name].as_str().filter(|text| !text.is_empty());
        text.map(str::to_owned)
    };
    let songs = album["tracks"].as_array().into_iter().flatten();
    Files {
        songs: songs.map(song).collect(),
        title: text("title"),
        artist: text("artist"),
        date: text("date"),
        barcode: text("barcode"),
        ..Files::default()
    }
}

fn song(track: &Value) -> Song {
    let isrcs = track["isrc"].as_array().into_iter().flatten();
    Song {
        title: track["title"].as_str().unwrap_or_default().to_owned(),
        disc: track["disc"].as_u64().and_then(|disc| disc.try_into().ok()),
        length: Duration::from_secs_f64(track["ms"].as_f64().unwrap_or_default() / 1000.0),
        isrcs: isrcs
            .filter_map(|isrc| isrc.as_str().map(str::to_owned))
            .collect(),
        ..Song::default()
    }
}

fn dumped(files: &Files, editions: &[Release], truth: Option<&str>) -> Value {
    let editions = editions.iter().map(|edition| {
        let comparison = recension_match::Comparison::new(files, edition);
        let pairs = comparison.pairs.iter();
        json!({
            "truth": Some(&*edition.id) == truth,
            "id": edition.id,
            "official": edition.is_official,
            "date": edition.date,
            "countries": edition.countries,
            "fit": comparison.fit(),
            "edition": comparison.edition(),
            "title": comparison.title,
            "missing": comparison.missing.len(),
            "extra": comparison.extra.len(),
            "barcode": format!("{:?}", comparison.barcode),
            "same_date": format!("{:?}", comparison.date),
            "pairs": pairs.map(|&Pair { title, difference, isrc, .. }| {
                json!([title, difference.map(|difference| difference.as_secs_f64()), isrc])
            }).collect::<Value>(),
        })
    });
    json!({ "known": truth.is_some(), "editions": editions.collect::<Value>() })
}
