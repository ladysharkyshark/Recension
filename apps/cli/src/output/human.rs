//! For people.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::Path;

use recension_engine::config::Config;
use recension_engine::core::library::{Album, Library, LibraryTrack, Matches};
use recension_engine::core::lossy::Plan;
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::tags::{Entry, Key};
use recension_engine::core::text::{count, duration, printable};
use recension_engine::lossy::run;
use recension_engine::matching::releases::compare::Pair;
use recension_engine::matching::releases::pick::{Candidate, Verdict};
use recension_engine::matching::releases::release::Release;
use recension_engine::matching::{self, Matched, Pick};
use recension_engine::scan::Summary;
use unicode_width::UnicodeWidthStr;

use crate::command::Id;

/// Columns don't get wider than this. Longer text sticks out instead, so that
/// one long title doesn't push everything else off the screen.
const WIDEST_COLUMN: usize = 40;

/// How many editions of an album to show. Famous ones have hundreds.
const EDITIONS: usize = 5;

pub fn summary(out: &mut impl Write, summary: &Summary) -> io::Result<()> {
    for warning in summary.warnings() {
        writeln!(out, "{warning}")?;
    }
    writeln!(out, "{summary}")
}

pub fn albums(out: &mut impl Write, library: &Library, found: &Matches) -> io::Result<()> {
    let rows = found.albums.iter().map(|&position| {
        let album = &library.albums()[position];
        [
            Id::Album(position).to_string(),
            optional(album.artist.as_deref()),
            album.year.map(|year| year.to_string()).unwrap_or_default(),
            optional(album.title.as_deref()),
            count(album.tracks.len(), "track"),
            library.describe_problems(album),
        ]
    });
    table(out, rows)?;
    unreadable(out, library, found)?;
    writeln!(out, "{}", count(found.albums.len(), "album"))
}

pub fn tracks(out: &mut impl Write, library: &Library, found: &Matches) -> io::Result<()> {
    let rows = found.tracks.iter().map(|&position| {
        let track = &library.tracks()[position];
        let tag = |key| optional(track.track.tags.first(key));
        [
            Id::Track(position).to_string(),
            tag(Key::Artist),
            tag(Key::Album),
            tag(Key::Title),
            duration(track.track.audio.duration),
            track.describe_problems(),
        ]
    });
    table(out, rows)?;
    unreadable(out, library, found)?;
    writeln!(out, "{}", count(found.tracks.len(), "track"))
}

pub fn album(out: &mut impl Write, library: &Library, album: &Album) -> io::Result<()> {
    let covers: Vec<_> = album.covers.iter().map(|p| path(p)).collect();
    let details = [
        ["Title", &optional(album.title.as_deref())],
        ["Artist", &optional(album.artist.as_deref())],
        [
            "Year",
            &optional(album.year.map(|y| y.to_string()).as_deref()),
        ],
        ["Folder", &path(&album.folder)],
        ["Covers", &optional(Some(&covers.join(", ")))],
        ["Album ID", &optional(album.musicbrainz_id.as_deref())],
        [
            "Problems",
            &optional(Some(&library.describe_problems(album))),
        ],
    ];
    table(out, details.map(|row| row.map(str::to_owned)))?;
    writeln!(out)?;

    let rows = album.tracks.clone().map(|position| {
        let track = &library.tracks()[position];
        [
            Id::Track(position).to_string(),
            optional(track.position().as_deref()),
            optional(track.track.tags.first(Key::Title)),
            duration(track.track.audio.duration),
            track.describe_problems(),
        ]
    });
    table(out, rows)
}

pub fn track(out: &mut impl Write, track: &LibraryTrack) -> io::Result<()> {
    let lyrics: Vec<_> = track.lyrics.iter().map(|p| path(p)).collect();
    let audio = &track.track.audio;
    let embedded = if audio.has_picture { "yes" } else { "no" };
    let details = [
        ["File", &path(&track.track.path)],
        ["Album", &Id::Album(track.album).to_string()],
        ["Format", &audio.to_string()],
        ["Length", &duration(audio.duration)],
        ["Lyrics files", &optional(Some(&lyrics.join(", ")))],
        ["Embedded cover", embedded],
        ["Problems", &optional(Some(&track.describe_problems()))],
    ];
    table(out, details.map(|row| row.map(str::to_owned)))?;
    writeln!(out)?;

    for entry in track.track.tags.entries() {
        match entry {
            Entry::Field { name, value } => {
                // Lyrics have many lines. Indent them to keep names findable.
                let value: Vec<_> = value.lines().map(printable).collect();
                writeln!(out, "{}={}", printable(name), value.join("\n    "))?;
            }
            Entry::Malformed(bytes) => writeln!(out, "damaged: {}", bytes.escape_ascii())?,
        }
    }
    Ok(())
}

pub fn problems(out: &mut impl Write, counts: &[(ProblemKind, usize)]) -> io::Result<()> {
    let rows = counts.iter().map(|&(kind, number)| {
        [
            kind.name().into(),
            count(number, kind.counts()),
            kind.meaning().into(),
        ]
    });
    table(out, rows)
}

pub fn settings(out: &mut impl Write, config: &Config) -> io::Result<()> {
    let settings = [
        ["library", &path(&config.library)],
        ["first-page", config.first_page.name()],
        ["theme", config.theme.name()],
        [
            "lossy-copy",
            &config.lossy_copy.as_deref().map_or("-".into(), path),
        ],
        ["lossy-bitrate", &config.lossy_bitrate.to_string()],
        ["countries", &optional(Some(&config.countries.join(" ")))],
    ];
    table(out, settings.map(|row| row.map(str::to_owned)))
}

/// Prints what would change in the lossy copy. If not `everything`, this leaves out
/// what happens to files from the library, because that's usually a long list.
pub fn plan(out: &mut impl Write, plan: &Plan, everything: bool) -> io::Result<()> {
    for (file, note) in &plan.notes {
        writeln!(out, "{}: {}", path(file), printable(&note.to_string()))?;
    }
    for action in &plan.actions {
        if let Some(existing) = action.trashes_existing() {
            writeln!(out, "trash   {} (it's in the way)", path(existing))?;
        }
        if everything || action.is_removal() {
            let (verb, file, details) = action.describe();
            let details = match details.as_str() {
                "" => String::new(),
                details => format!(" ({})", printable(details)),
            };
            writeln!(out, "{verb:<6}  {}{details}", path(file))?;
        }
    }
    if plan.actions.is_empty() {
        writeln!(out, "The lossy copy is up to date.")
    } else {
        writeln!(out, "The lossy copy: {plan}")
    }
}

pub fn lossy_summary(out: &mut impl Write, summary: &run::Summary) -> io::Result<()> {
    for (file, error) in &summary.without_picture {
        writeln!(out, "{} has no cover: {}", path(file), printable(error))?;
    }
    for (file, reason) in &summary.trashed {
        if reason.is_none() {
            let file = path(file);
            writeln!(out, "{file} went to the trash, because something failed")?;
        }
    }
    for (file, error) in &summary.failures {
        writeln!(out, "Couldn't update {}: {}", path(file), printable(error))?;
    }
    writeln!(out, "The lossy copy: {summary}")
}

/// Prints the releases of all albums that have none in their files, or where someone
/// chose another one.
pub fn picks(
    out: &mut impl Write,
    library: &Library,
    picks: &HashMap<usize, Pick>,
    summary: &matching::Summary,
) -> io::Result<()> {
    let mut positions: Vec<_> = picks.keys().copied().collect();
    positions.sort_unstable();
    let rows = positions.iter().map(|position| {
        let album = &library.albums()[*position];
        let pick = &picks[position];
        [
            Id::Album(*position).to_string(),
            optional(album.artist.as_deref()),
            optional(album.title.as_deref()),
            optional(pick.release.as_ref().map(release).as_deref()),
            verdict(pick.verdict, pick.is_chosen),
        ]
    });
    table(out, rows)?;
    for (title, error) in &summary.failures {
        writeln!(out, "Skipped {}: {}", printable(title), printable(error))?;
    }
    let found = picks.values().filter(|pick| pick.release.is_some()).count();
    let doubtful = picks
        .values()
        .filter(|pick| pick.release.is_some() && pick.verdict.needs_attention());
    writeln!(
        out,
        "{} without a release in the files: {found} found, {} of them to check",
        count(picks.len(), "album"),
        doubtful.count(),
    )
}

/// Prints the releases that an album could be, and compares its tracks with the
/// first one.
pub fn editions(out: &mut impl Write, matched: &Matched, everything: bool) -> io::Result<()> {
    let files = &matched.files;
    writeln!(
        out,
        "{} by {}, {}",
        printable(files.title.as_deref().unwrap_or("Untitled")),
        printable(files.artist.as_deref().unwrap_or("unknown")),
        count(files.songs.len(), "track"),
    )?;
    let candidates = &matched.matches.candidates;
    let shown = if everything {
        candidates.len()
    } else {
        EDITIONS.min(candidates.len())
    };
    for (index, candidate) in candidates[..shown].iter().enumerate() {
        let Candidate {
            release: edition,
            comparison,
        } = candidate;
        writeln!(out)?;
        writeln!(out, "{}. {}", index + 1, printable(&release(edition)))?;
        if index == 0 || edition.title != candidates[0].release.title {
            let (title, artist) = (printable(&edition.title), printable(&edition.artist));
            writeln!(out, "   {title} by {artist}")?;
        }
        let reasons = comparison.reasons();
        let reasons: Vec<_> = reasons.iter().map(ToString::to_string).collect();
        writeln!(out, "   {}", reasons.join(", "))?;
        writeln!(out, "   {}", printable(&edition.url()))?;
    }
    if shown < candidates.len() {
        let hidden = candidates.len() - shown;
        writeln!(out, "\n{hidden} more. Add --all to show them.")?;
    }
    writeln!(out)?;
    let verdict = verdict(matched.matches.verdict, matched.is_chosen);
    if matched.matches.verdict != Verdict::NoMatch
        && let Some(best) = candidates.first()
    {
        comparison(out, matched, best)?;
        writeln!(out, "Number 1: {verdict}")
    } else {
        writeln!(out, "{verdict}")
    }
}

/// Prints the tracks of a release beside the files.
fn comparison(out: &mut impl Write, matched: &Matched, candidate: &Candidate) -> io::Result<()> {
    let Candidate {
        release,
        comparison,
    } = candidate;
    let position = |disc: usize, track: usize| {
        let number = release.discs[disc].tracks[track].position;
        if release.discs.len() > 1 {
            format!("{}-{number:02}", disc + 1)
        } else {
            format!("{number:02}")
        }
    };
    let mut rows = Vec::new();
    for &Pair {
        song,
        track: place,
        difference,
        ..
    } in &comparison.pairs
    {
        let song = &matched.files.songs[song];
        let track = &release.discs[place.disc].tracks[place.track];
        let difference = difference.map_or("-".to_owned(), |difference| {
            format!("{:.1} s", difference.as_secs_f64())
        });
        let title = if song.title == track.title {
            String::new()
        } else {
            format!("your file says {}", song.title)
        };
        rows.push((
            place,
            [
                position(place.disc, place.track),
                track.title.clone(),
                duration(song.length),
                difference,
                title,
            ],
        ));
    }
    for &place in &comparison.missing {
        let track = &release.discs[place.disc].tracks[place.track];
        let length = track.length.map_or("-".to_owned(), duration);
        let row = [
            position(place.disc, place.track),
            track.title.clone(),
            length,
            "-".to_owned(),
            "missing".to_owned(),
        ];
        rows.push((place, row));
    }
    rows.sort_by_key(|(place, _)| *place);
    let extra = comparison.extra.iter().map(|&song| {
        let song = &matched.files.songs[song];
        [
            "-".to_owned(),
            song.title.clone(),
            duration(song.length),
            "-".to_owned(),
            "not on this release".to_owned(),
        ]
    });
    table(out, rows.into_iter().map(|(_, row)| row).chain(extra))?;
    writeln!(out)
}

/// What distinguishes a release from others, like `1997-09-22, GB, CD, One Little
/// Indian TPLP 71 CD`.
fn release(release: &Release) -> String {
    let labels = release.labels.iter().map(|label| {
        let parts = [&label.name, &label.catalog_number];
        let parts: Vec<_> = parts.into_iter().flatten().map(String::as_str).collect();
        parts.join(" ")
    });
    let details = [
        release.date.clone().unwrap_or_default(),
        release.countries.join(" "),
        release.formats(),
    ];
    let details = details.into_iter().chain(labels);
    let details = details.chain([release.comment.clone()]);
    let details: Vec<_> = details.filter(|text| !text.is_empty()).collect();
    details.join(", ")
}

fn verdict(verdict: Verdict, is_chosen: bool) -> String {
    match verdict {
        Verdict::Kept(None) if is_chosen => "chosen by you".to_owned(),
        Verdict::Kept(None) => "this ID is in your files".to_owned(),
        _ => verdict.to_string(),
    }
}

fn unreadable(out: &mut impl Write, library: &Library, found: &Matches) -> io::Result<()> {
    for &position in &found.unreadable {
        let file = &library.unreadable()[position];
        let error = printable(&file.error);
        writeln!(out, "Couldn't read {}: {error}", path(&file.path))?;
    }
    Ok(())
}

/// Prints rows with their columns lined up.
fn table<const N: usize>(
    out: &mut impl Write,
    rows: impl IntoIterator<Item = [String; N]>,
) -> io::Result<()> {
    let rows: Vec<[String; N]> = rows
        .into_iter()
        .map(|row| row.map(|cell| printable(&cell)))
        .collect();
    let widths: [usize; N] = std::array::from_fn(|column| {
        let widths = rows.iter().map(|row| row[column].width());
        widths.max().unwrap_or(0).min(WIDEST_COLUMN)
    });
    for row in &rows {
        let mut line = String::new();
        for (cell, width) in row.iter().zip(widths) {
            // `{:width$}` would count characters, but some take two columns.
            let padding = width.saturating_sub(cell.width()) + 2;
            let _ = write!(line, "{cell}{:padding$}", "");
        }
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}

fn path(path: &Path) -> String {
    match path.to_string_lossy() {
        text if text.is_empty() => ".".to_owned(),
        text => printable(&text),
    }
}

/// `-` if there's nothing.
fn optional(text: Option<&str>) -> String {
    match text {
        None | Some("") => "-".to_owned(),
        Some(text) => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printed<const N: usize>(rows: &[[&str; N]]) -> String {
        let mut out = Vec::new();
        table(&mut out, rows.iter().map(|row| row.map(str::to_owned))).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn lines_up_wide_characters() {
        let rows = [["椎名林檎", "x"], ["Björk", "y"]];
        assert_eq!(printed(&rows), "椎名林檎  x\nBjörk     y\n");
    }

    #[test]
    fn keeps_long_text_whole() {
        let long = "a".repeat(50);
        let expected = format!("{long}  x\nb{}y\n", " ".repeat(41));
        assert_eq!(printed(&[[&long, "x"], ["b", "y"]]), expected);
    }

    #[test]
    fn tags_cannot_control_the_terminal() {
        assert_eq!(
            printed(&[["\x1b[2J\r\nhi"]]),
            "\u{fffd}[2J\u{fffd}\u{fffd}hi\n"
        );
    }
}
