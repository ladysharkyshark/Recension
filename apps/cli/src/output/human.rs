//! For people.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use recension_engine::core::library::{Album, Library, LibraryTrack, Matches};
use recension_engine::core::problem::{Problem, ProblemKind};
use recension_engine::core::tags::{Entry, Key};
use recension_engine::scan::Summary;
use unicode_width::UnicodeWidthStr;

use crate::command::Id;

/// Columns don't get wider than this. Longer text sticks out instead, so that
/// one long title doesn't push everything else off the screen.
const WIDEST_COLUMN: usize = 40;

pub fn summary(out: &mut impl Write, summary: &Summary) -> io::Result<()> {
    for (folder, error) in &summary.unreadable_folders {
        writeln!(out, "Couldn't read the folder {}: {error}", path(folder))?;
    }
    for folder in &summary.linked_folders {
        writeln!(out, "Skipped the linked folder {}", path(folder))?;
    }
    writeln!(
        out,
        "{}: {} new, {} changed, {} gone",
        count(summary.files, "file"),
        summary.added,
        summary.updated,
        summary.removed,
    )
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
            list(&album_problems(library, album)),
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
            time(track.track.audio.duration),
            list(&track.problems),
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
        ["Problems", &optional(Some(&list(&album.problems)))],
    ];
    table(out, details.map(|row| row.map(str::to_owned)))?;
    writeln!(out)?;

    let rows = album.tracks.clone().map(|position| {
        let track = &library.tracks()[position];
        let number = |key| track.track.tags.number(key);
        let place = match (number(Key::DiscNumber), number(Key::TrackNumber)) {
            (Some(disc), Some(track)) => format!("{disc}-{track:02}"),
            (None, Some(track)) => format!("{track:02}"),
            (_, None) => "?".to_owned(),
        };
        [
            Id::Track(position).to_string(),
            place,
            optional(track.track.tags.first(Key::Title)),
            time(track.track.audio.duration),
            list(&track.problems),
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
        ["Length", &time(audio.duration)],
        ["Lyrics files", &optional(Some(&lyrics.join(", ")))],
        ["Embedded cover", embedded],
        ["Problems", &optional(Some(&list(&track.problems)))],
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
        let (thing, meaning) = match kind {
            ProblemKind::Lyrics => ("track", "missing or unsynced lyrics"),
            ProblemKind::Cover => ("album", "no cover in the folder"),
            ProblemKind::MusicBrainz => ("track", "missing MusicBrainz IDs"),
            ProblemKind::Format => ("track", "not 16-bit FLAC at 44.1 or 48 kHz"),
            ProblemKind::Tags => ("track", "missing or damaged tags"),
            ProblemKind::Unreadable => ("file", "couldn't be read"),
        };
        [kind.name().into(), count(number, thing), meaning.into()]
    });
    table(out, rows)
}

/// The album's own problems, then those of its tracks with how many have them.
fn album_problems(library: &Library, album: &Album) -> Vec<String> {
    let mut found: Vec<String> = album.problems.iter().map(Problem::to_string).collect();
    let mut counted: Vec<(Problem, usize)> = Vec::new();
    for track in &library.tracks()[album.tracks.clone()] {
        for &problem in &track.problems {
            match counted.iter_mut().find(|(known, _)| *known == problem) {
                Some((_, count)) => *count += 1,
                None => counted.push((problem, 1)),
            }
        }
    }
    found.extend(counted.into_iter().map(|(problem, count)| {
        if count == album.tracks.len() {
            problem.to_string()
        } else {
            format!("{problem} ({count})")
        }
    }));
    found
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

/// Replaces control characters, because a tag could otherwise do anything a
/// program can do to the terminal.
fn printable(text: &str) -> String {
    text.replace(char::is_control, "\u{fffd}")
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

fn list(problems: &[impl ToString]) -> String {
    let problems: Vec<_> = problems.iter().map(ToString::to_string).collect();
    problems.join(", ")
}

fn count(number: usize, thing: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {thing}{plural}")
}

fn time(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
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

    #[test]
    fn times_are_short() {
        let time = |seconds| super::time(Duration::from_secs(seconds));
        assert_eq!(
            [time(9), time(605), time(3661)],
            ["0:09", "10:05", "1:01:01"]
        );
    }
}
