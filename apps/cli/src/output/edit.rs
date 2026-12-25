//! Changes to albums in the library, for people.

use std::io::{self, Write};

use recension_engine::core::tags::{Entry, Key};
use recension_engine::core::text::{count, printable};
use recension_engine::edit::{Album, Change, Edit};
use recension_engine::import::run::Summary;

use super::human::{path, table, verdict};

pub fn title(album: &Album) -> String {
    printable(&album.found.title())
}

/// Every tag and every file that would change. Returns whether that's nothing at all.
pub fn plan(out: &mut impl Write, edit: &Edit, all_tags: bool) -> io::Result<bool> {
    let plan = edit.plan();
    let (mut albums, mut songs, mut files, mut trash) = (0, 0, 0, 0);
    for (position, (album, planned)) in edit.albums.iter().zip(&plan).enumerate() {
        writeln!(out, "\n{}. {}", position + 1, title(album))?;
        let found = &album.found;
        if let Some(open) = album.open_question() {
            let verdict = verdict(open, false);
            writeln!(out, "   ? which release is it? {verdict}")?;
        } else if album.wants_release
            && let Some(candidate) = found.candidate()
        {
            let details = printable(&candidate.release.details());
            if found.is_confirmed {
                writeln!(out, "   release  {details}")?;
            } else {
                let verdict = verdict(found.matches.verdict, false);
                writeln!(out, "   release  {details} ({verdict})")?;
            }
        }
        if planned.is_empty() {
            writeln!(out, "   nothing changes")?;
        } else {
            albums += 1;
            songs += planned.retagged.len();
            files += planned.written.len();
            trash += planned.replaced.len();
        }

        let is_shown =
            |change: &&Change| change.now != change.after && (all_tags || !change.now.is_empty());
        for change in planned.shared.iter().filter(is_shown) {
            writeln!(out, "   tag    {}", describe(change))?;
        }
        for (song, changes) in planned.songs.iter().enumerate() {
            for change in changes.iter().filter(is_shown) {
                writeln!(out, "   tag    song {}, {}", song + 1, describe(change))?;
            }
        }
        if !all_tags {
            let is_new = |change: &&Change| change.now.is_empty() && !change.after.is_empty();
            let new = planned.shared.iter().filter(is_new).count() * planned.songs.len()
                + planned.songs.iter().flatten().filter(is_new).count();
            if new > 0 {
                writeln!(out, "   and {}", count(new, "new tag"))?;
            }
        }
        for (old, _) in &planned.replaced {
            writeln!(out, "   trash  {}", path(old))?;
        }
        for (new, _) in &planned.written {
            writeln!(out, "   new    {}", path(new))?;
        }
        for note in &planned.notes {
            writeln!(out, "   ! {}", printable(note))?;
        }
    }
    let changes = [
        (songs, format!("new tags for {}", count(songs, "song"))),
        (files, count(files, "new file")),
        (trash, format!("{} to the trash", count(trash, "file"))),
    ];
    let changes = changes.into_iter().filter(|(count, _)| *count > 0);
    let changes: Vec<_> = changes.map(|(_, text)| text).collect();
    if albums > 0 {
        let albums = count(albums, "album");
        writeln!(out, "\n{albums} to change: {}", changes.join(", "))?;
    }
    Ok(albums == 0)
}

fn describe(change: &Change) -> String {
    let now = change.now.join("; ");
    let now = if now.is_empty() { "-" } else { &now };
    let after = if change.after.is_empty() {
        "removed"
    } else {
        &change.after.join("; ")
    };
    printable(&format!("{}: {now} → {after}", change.name))
}

/// The tags of these songs, which are positions in each album.
pub fn tags(out: &mut impl Write, edit: &Edit, songs: &[Vec<usize>]) -> io::Result<()> {
    let mut rows: Vec<(String, Option<String>)> = Vec::new();
    let songs = edit.albums.iter().zip(songs);
    let songs = songs.flat_map(|(album, songs)| songs.iter().map(|&song| album.tags(song)));
    let songs: Vec<_> = songs.collect();
    for entry in songs.iter().flat_map(|tags| tags.entries()) {
        let Entry::Field { name, .. } = entry else {
            continue;
        };
        let name = name.to_ascii_uppercase();
        if Key::Lyrics.names().contains(&&*name) || rows.iter().any(|(known, _)| *known == name) {
            continue;
        }
        let mut values = songs
            .iter()
            .map(|tags| tags.named(&name).collect::<Vec<_>>().join("; "));
        let first = values.next();
        let is_shared = values.all(|other| Some(other) == first);
        rows.push((name, first.filter(|_| is_shared)));
    }
    let rows = rows.into_iter().map(|(name, value)| {
        let value = value.map_or("(different for each song)".to_owned(), |it| printable(&it));
        [printable(&name), value]
    });
    table(out, rows)
}

pub fn summary(out: &mut impl Write, edit: &Edit, summary: &Summary) -> io::Result<()> {
    let title = |album: usize| title(&edit.albums[album]);
    for &album in &summary.imported {
        writeln!(out, "Changed {}", title(album))?;
    }
    for (album, error) in &summary.failures {
        let error = printable(error);
        writeln!(out, "Couldn't change {}: {error}", title(*album))?;
    }
    Ok(())
}
