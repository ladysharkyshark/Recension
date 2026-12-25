//! Songs in the library that should have another format, for people.

use std::io::{self, Write};

use recension_engine::convert::Prepared;
use recension_engine::core::text::{count, printable};
use recension_engine::import::run::Summary;

use super::human::path;
use super::import::kept_originals;

pub fn plan(out: &mut impl Write, prepared: &Prepared) -> io::Result<()> {
    kept_originals(out, &prepared.kept_originals)?;
    for album in prepared.albums() {
        writeln!(out, "{}", prepared.title(album))?;
        for line in prepared.describe(album) {
            writeln!(out, "   {line}")?;
        }
    }
    for (song, reason) in prepared.left_out() {
        writeln!(out, "{} stays: {reason}", path(song))?;
    }
    let totals = prepared.totals();
    if totals.waiting > 0 {
        let waiting = count(totals.waiting, "more album");
        writeln!(
            out,
            "There isn't enough space for {waiting}. Empty the trash, and convert again."
        )?;
    }
    if totals.albums == 0 {
        return writeln!(out, "Nothing to convert");
    }
    writeln!(out, "{totals}. The old files go to the trash.")
}

pub fn summary(out: &mut impl Write, prepared: &Prepared, summary: &Summary) -> io::Result<()> {
    let title = |album: usize| prepared.title(&prepared.albums()[album]);
    for &album in &summary.imported {
        writeln!(out, "Converted {}", title(album))?;
    }
    for (album, error) in &summary.failures {
        writeln!(
            out,
            "Couldn't convert {}: {}",
            title(*album),
            printable(error)
        )?;
    }
    Ok(())
}
