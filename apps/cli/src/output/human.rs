//! For people.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::Path;

use recension_engine::config::Config;
use recension_engine::core::library::{Album, Library, LibraryTrack, Matches};
use recension_engine::core::lossy::{Action, Existing, Method, Plan};
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::tags::{Entry, Key};
use recension_engine::core::text::{count, duration, printable};
use recension_engine::lossy::run;
use recension_engine::scan::Summary;
use unicode_width::UnicodeWidthStr;

use crate::command::Id;

/// Columns don't get wider than this. Longer text sticks out instead, so that
/// one long title doesn't push everything else off the screen.
const WIDEST_COLUMN: usize = 40;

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
        let (verb, file, details) = match action {
            Action::Move { from, to, .. } => ("move", from, format!(" to {}", path(to))),
            Action::Make { output, origin, .. } if origin.method == Method::Copy => {
                ("copy", output, String::new())
            }
            Action::Make { output, .. } => ("encode", output, String::new()),
            Action::Delete(file) => ("delete", file, String::new()),
            Action::Trash(file, reason) => ("trash", file, format!(" ({reason})")),
        };
        let existing = match action {
            Action::Move { to, existing, .. } if *existing == Existing::Trash => Some(to),
            Action::Make {
                output, existing, ..
            } if *existing == Existing::Trash => Some(output),
            _ => None,
        };
        if let Some(existing) = existing {
            writeln!(out, "trash   {} (it's in the way)", path(existing))?;
        }
        if everything || matches!(action, Action::Delete(_) | Action::Trash(..)) {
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
