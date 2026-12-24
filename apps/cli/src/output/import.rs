//! New albums, for people.

use std::io::{self, Write};

use recension_engine::core::import::Content;
use recension_engine::core::lyrics::has_timestamps;
use recension_engine::core::text::{count, printable};
use recension_engine::core::track::Audio;
use recension_engine::import::run::Summary;
use recension_engine::import::{Album, CoverOrigin, Import, Plan, Planned, Status};
use recension_engine::matching::releases::tags::Change;

use super::human::{path, table, verdict};

/// What can't be imported at all, and what's left of the last import.
pub fn problems(out: &mut impl Write, import: &Import) -> io::Result<()> {
    for file in &import.unreadable {
        let error = printable(&file.error);
        writeln!(out, "Couldn't read {}: {error}", path(&file.path))?;
    }
    kept_originals(out, &import.kept_originals)
}

fn kept_originals(
    out: &mut impl Write,
    originals: &[(std::path::PathBuf, String)],
) -> io::Result<()> {
    for (file, error) in originals {
        let error = printable(error);
        writeln!(out, "Couldn't move {} to the trash: {error}", path(file))?;
    }
    Ok(())
}

/// What an album is, and what was found for it.
pub fn album(out: &mut impl Write, position: usize, album: &Album) -> io::Result<()> {
    let candidate = album.candidate();
    let artist = candidate.map(|candidate| &candidate.release.artist);
    let artist = artist.or(album.files.artist.as_ref());
    writeln!(
        out,
        "\n{}. {} by {}, {}",
        position + 1,
        printable(&album.title()),
        printable(artist.map_or("unknown", String::as_str)),
        count(album.songs.len(), "song"),
    )?;
    let release = match candidate {
        Some(candidate) if album.is_confirmed => candidate.release.details(),
        Some(candidate) => {
            let details = candidate.release.details();
            format!("{details} ({})", verdict(album.matches.verdict, false))
        }
        None => "none, so it keeps its own tags".to_owned(),
    };
    let cover = match album.cover.as_ref().map(|cover| &cover.origin) {
        Some(CoverOrigin::File(file, _)) => path(file.strip_prefix(&album.folder).unwrap_or(file)),
        Some(CoverOrigin::Song(_)) => "from inside of the songs".to_owned(),
        Some(CoverOrigin::Release) => "from the Cover Art Archive".to_owned(),
        Some(CoverOrigin::OtherEdition) => {
            "from the Cover Art Archive, for another edition".to_owned()
        }
        None => "none".to_owned(),
    };
    let lyrics = album.songs.iter().filter_map(|song| song.lyrics.text());
    let (synced, plain): (Vec<_>, Vec<_>) = lyrics.partition(|text| has_timestamps(text));
    let songs = count(album.songs.len(), "song");
    let lyrics = match (synced.len(), plain.len()) {
        (0, 0) => "none".to_owned(),
        (synced, 0) => format!("{synced} of {songs}"),
        (synced, plain) => format!("{} of {songs}, {plain} without timestamps", synced + plain),
    };
    let rows = [
        ["   folder", &path(&album.folder)],
        ["   release", &release],
        ["   cover", &cover],
        ["   lyrics", &lyrics],
    ];
    table(out, rows.map(|row| row.map(str::to_owned)))?;
    for line in album.warnings.iter().chain(&album.unanswered) {
        writeln!(out, "   ! {}", printable(line))?;
    }
    Ok(())
}

/// Compares a new album with those in the library that seem to be the same.
pub fn duplicates(
    out: &mut impl Write,
    import: &Import,
    position: usize,
    existing: &[usize],
) -> io::Result<()> {
    let album = &import.albums[position];
    writeln!(
        out,
        "{} is already in the library:",
        printable(&album.title())
    )?;
    let format = |audio: Option<&Audio>| audio.map_or("-".to_owned(), Audio::to_string);
    let release = album
        .candidate()
        .map(|candidate| candidate.release.details());
    let new = [
        "new".to_owned(),
        path(&album.folder),
        count(album.songs.len(), "song"),
        format(album.songs.first().map(|song| &song.audio)),
        release.unwrap_or_default(),
    ];
    let library = import.library();
    let old = existing.iter().map(|&position| {
        let album = &library.albums()[position];
        let tracks = &library.tracks()[album.tracks.clone()];
        let with_lyrics = tracks.iter().filter(|track| !track.lyrics.is_empty());
        [
            "library".to_owned(),
            path(&album.folder),
            count(tracks.len(), "song"),
            format(tracks.first().map(|track| &track.track.audio)),
            format!("{} with lyrics files", with_lyrics.count()),
        ]
    });
    table(out, [new].into_iter().chain(old))
}

/// Every file that would change.
pub fn plan(out: &mut impl Write, import: &Import, plan: &Plan, all_tags: bool) -> io::Result<()> {
    let (mut albums, mut files) = (0, 0);
    for (position, planned) in plan.albums.iter().enumerate() {
        let album = &import.albums[position];
        let title = printable(&album.title());
        writeln!(out, "\n{}. {title}", position + 1)?;
        match &planned.status {
            Status::Skipped => writeln!(out, "   skipped")?,
            Status::Undecided(questions) => {
                for question in questions {
                    writeln!(out, "   ? {}", printable(&question.to_string()))?;
                }
            }
            Status::Impossible => {
                for problem in &planned.plan.problems {
                    writeln!(out, "   ! {problem}")?;
                }
            }
            Status::Ready => {
                albums += 1;
                files += planned.plan.files.len();
                changes(out, album, planned, all_tags)?;
            }
        }
    }
    if !plan.left_out.is_empty() {
        writeln!(out, "\nThese files stay where they are:")?;
        for file in &plan.left_out {
            writeln!(out, "   {}", path(file))?;
        }
    }
    writeln!(out)?;
    for (space, name) in [
        (plan.library, "the library"),
        (plan.work, "the work folder"),
    ] {
        if let Some(free) = space.free.filter(|_| space.is_short()) {
            let (needed, free) = (size(space.needed), size(free));
            writeln!(
                out,
                "This may need {needed}, but {name} only has {free} left."
            )?;
        }
    }
    let size = size(plan.library.needed);
    let (albums, files) = (count(albums, "album"), count(files, "new file"));
    writeln!(out, "{albums} to import: {files}, up to {size}")
}

fn changes(
    out: &mut impl Write,
    album: &Album,
    planned: &Planned,
    all_tags: bool,
) -> io::Result<()> {
    for old in &planned.plan.replaced {
        writeln!(out, "   trash  {}", path(old))?;
    }
    for file in &planned.plan.files {
        let note = match file.content {
            Content::Song(song, Some(to)) => format!(
                " (from {}, converted to {}-bit, {} kHz)",
                album.songs[song].audio,
                to.bit_depth,
                f64::from(to.sample_rate) / 1000.0
            ),
            _ => String::new(),
        };
        writeln!(out, "   new    {}{note}", path(&file.path))?;
    }
    for note in &planned.plan.notes {
        writeln!(out, "   ! {note}")?;
    }

    let songs: Vec<Vec<Change>> = (0..album.songs.len())
        .map(|song| album.changes(song))
        .collect();
    let show = |change: &Change| {
        let (now, after) = (change.now.join("; "), change.after.join("; "));
        let now = if now.is_empty() { "-".to_owned() } else { now };
        printable(&format!("{}: {now} → {after}", change.name))
    };
    let is_shown = |change: &&Change| all_tags || !change.now.is_empty();
    let is_shared = |change: &Change| songs.iter().all(|song| song.contains(change));
    let first = songs.first().into_iter().flatten();
    for change in first.filter(is_shown).filter(|change| is_shared(change)) {
        writeln!(out, "   tag    {}", show(change))?;
    }
    for (song, changes) in songs.iter().enumerate() {
        let own = changes.iter().filter(is_shown);
        for change in own.filter(|change| !is_shared(change)) {
            writeln!(out, "   tag    song {}, {}", song + 1, show(change))?;
        }
    }
    let new = songs
        .iter()
        .flatten()
        .filter(|change| change.now.is_empty());
    if !all_tags {
        writeln!(out, "   and {}", count(new.count(), "new tag"))?;
    }
    Ok(())
}

pub fn summary(out: &mut impl Write, import: &Import, summary: &Summary) -> io::Result<()> {
    let title = |album: usize| printable(&import.albums[album].title());
    for &album in &summary.imported {
        writeln!(out, "Imported {}", title(album))?;
    }
    for (album, error) in &summary.failures {
        writeln!(
            out,
            "Couldn't import {}: {}",
            title(*album),
            printable(error)
        )?;
    }
    kept_originals(out, &summary.kept_originals)
}

/// Like `1.2 GB`.
fn size(bytes: u64) -> String {
    let megabytes = bytes.div_ceil(1_000_000);
    if megabytes < 1000 {
        format!("{megabytes} MB")
    } else {
        format!("{:.1} GB", megabytes as f64 / 1000.0)
    }
}
