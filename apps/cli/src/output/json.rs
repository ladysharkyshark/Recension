//! For scripts.
//!
//! Paths are relative to the library. JSON can't hold paths that aren't UTF-8,
//! so those have `�` in them.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::path::Path;

use recension_engine::core::library::{Library, Matches};
use recension_engine::core::problem::{Problem, ProblemKind};
use recension_engine::core::tags::Key;
use recension_engine::matching::releases::release::Release;
use recension_engine::matching::{self, Matched, Pick};
use serde_json::{Value, json};

use crate::command::Id;

pub fn albums(out: &mut impl Write, library: &Library, found: &Matches) -> io::Result<()> {
    let albums = found.albums.iter().map(|&position| {
        let album = &library.albums()[position];
        json!({
            "id": Id::Album(position).to_string(),
            "folder": path(&album.folder),
            "title": album.title,
            "artist": album.artist,
            "year": album.year,
            "musicbrainz_id": album.musicbrainz_id,
            "covers": paths(&album.covers),
            "tracks": album.tracks.len(),
            "problems": list(&album.problems),
        })
    });
    let albums: Value = albums.collect();
    print(
        out,
        &json!({ "albums": albums, "unreadable": unreadable(library, found) }),
    )
}

pub fn tracks(out: &mut impl Write, library: &Library, found: &Matches) -> io::Result<()> {
    let tracks = found.tracks.iter().map(|&position| {
        let track = &library.tracks()[position];
        let audio = &track.track.audio;
        let tag = |key| track.track.tags.first(key);
        json!({
            "id": Id::Track(position).to_string(),
            "path": path(&track.track.path),
            "title": tag(Key::Title),
            "artist": tag(Key::Artist),
            "album": tag(Key::Album),
            "album_id": Id::Album(track.album).to_string(),
            "disc": track.track.tags.number(Key::DiscNumber),
            "track": track.track.tags.number(Key::TrackNumber),
            "recording_id": tag(Key::RecordingId),
            "codec": audio.codec.to_string(),
            "sample_rate": audio.sample_rate,
            "bit_depth": audio.bit_depth,
            "channels": audio.channels,
            "seconds": audio.duration.as_secs_f64(),
            "lyrics": paths(&track.lyrics),
            "problems": list(&track.problems),
        })
    });
    let tracks: Value = tracks.collect();
    print(
        out,
        &json!({ "tracks": tracks, "unreadable": unreadable(library, found) }),
    )
}

pub fn problems(out: &mut impl Write, counts: &[(ProblemKind, usize)]) -> io::Result<()> {
    let counts = counts.iter().map(|(kind, count)| (kind.name(), *count));
    print(out, &counts.collect())
}

pub fn picks(
    out: &mut impl Write,
    library: &Library,
    picks: &HashMap<usize, Pick>,
    summary: &matching::Summary,
) -> io::Result<()> {
    // Sorted by position.
    let picks: BTreeMap<_, _> = picks.iter().collect();
    let albums = picks.into_iter().map(|(&position, pick)| {
        let album = &library.albums()[position];
        json!({
            "id": Id::Album(position).to_string(),
            "folder": path(&album.folder),
            "title": album.title,
            "artist": album.artist,
            "verdict": pick.verdict.name(),
            "text": pick.verdict.to_string(),
            "chosen": pick.is_chosen,
            "release": pick.release.as_ref().map(release),
        })
    });
    let albums: Value = albums.collect();
    let failures = summary.failures.iter();
    let failures: Value = failures
        .map(|(title, error)| json!({ "title": title, "error": error }))
        .collect();
    print(out, &json!({ "albums": albums, "failures": failures }))
}

pub fn editions(out: &mut impl Write, results: &[Matched]) -> io::Result<()> {
    let albums = results.iter().map(|matched| {
        let releases = matched.matches.candidates.iter().map(|candidate| {
            let reasons = candidate.comparison.reasons();
            let mut release = release(&candidate.release);
            release["fit"] = candidate.comparison.fit().into();
            release["reasons"] = reasons.iter().map(ToString::to_string).collect();
            release
        });
        json!({
            "id": matched.album.map(|position| Id::Album(position).to_string()),
            "folder": path(&matched.folder),
            "title": matched.files.title,
            "artist": matched.files.artist,
            "verdict": matched.matches.verdict.name(),
            "text": matched.matches.verdict.to_string(),
            "chosen": matched.is_chosen,
            "releases": releases.collect::<Value>(),
        })
    });
    let albums: Value = albums.collect();
    print(out, &json!({ "albums": albums }))
}

fn release(release: &Release) -> Value {
    let labels = release.labels.iter();
    let labels: Value = labels
        .map(|label| json!({ "name": label.name, "catalog_number": label.catalog_number }))
        .collect();
    json!({
        "id": release.id,
        "group_id": release.group,
        "url": release.url(),
        "title": release.title,
        "artist": release.artist,
        "comment": release.comment,
        "date": release.date,
        "countries": release.countries,
        "barcode": release.barcode,
        "formats": release.formats(),
        "labels": labels,
    })
}

fn unreadable(library: &Library, found: &Matches) -> Value {
    let files = found.unreadable.iter().map(|&position| {
        let file = &library.unreadable()[position];
        json!({ "path": path(&file.path), "error": file.error })
    });
    files.collect()
}

fn list(problems: &[Problem]) -> Value {
    let problems = problems
        .iter()
        .map(|problem| json!({ "kind": problem.kind().name(), "text": problem.to_string() }));
    problems.collect()
}

fn paths(paths: &[impl AsRef<Path>]) -> Value {
    paths.iter().map(|p| path(p.as_ref())).collect()
}

fn path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn print(out: &mut impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, value)?;
    writeln!(out)
}
