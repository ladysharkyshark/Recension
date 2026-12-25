//! Changes albums that are in the library already.

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, bail};
use recension_engine::Running;
use recension_engine::edit::{Album, Done, Edit, read_cover, read_lyrics};
use recension_engine::import::Event;
use recension_engine::import::run::Event as RunEvent;
use recension_engine::matching::Matched;

use crate::import::{Mode, number, progress};
use crate::output::{edit as output, human};
use crate::session::{Session, ask, is_yes};

/// What someone wants to change by hand.
pub struct Wishes {
    pub set: Vec<(String, String)>,
    pub remove: Vec<String>,
    pub lyrics: Option<PathBuf>,
    pub remove_lyrics: bool,
    pub cover: Option<PathBuf>,
}

impl Wishes {
    const fn is_empty(&self) -> bool {
        self.set.is_empty()
            && self.remove.is_empty()
            && self.lyrics.is_none()
            && !self.remove_lyrics
            && self.cover.is_none()
    }
}

/// Fixes what `running` has found.
pub fn fix(
    session: &Session,
    running: Running<Event, Option<Edit>>,
    mode: Mode,
    all_tags: bool,
    keep: &[String],
    out: &mut impl Write,
) -> anyhow::Result<Done> {
    let Some(mut edit) = session.wait(running, progress)? else {
        bail!("stopped before changing anything");
    };
    loop {
        for album in &mut edit.albums {
            for name in keep {
                album.keep_tag(0..album.found.songs.len(), name);
            }
        }
        let is_empty = output::plan(out, &edit, all_tags)?;
        match mode {
            Mode::Show => return Ok(Done::default()),
            Mode::Yes => break,
            Mode::Ask => {}
        }
        let mut albums = edit.albums.iter();
        if is_empty && albums.all(|album| album.open_question().is_none()) {
            break;
        }
        let question = if edit.albums.iter().any(|album| album.wants_release) {
            "Write this? Or enter an album's number to change its release. [y/N] "
        } else {
            "Write this? [y/N] "
        };
        let answer = ask(question, out)?.unwrap_or_default();
        if is_yes(&answer) {
            break;
        }
        let Some(position) = number(&answer, edit.albums.len()) else {
            bail!("nothing changed");
        };
        choose_release(session, &mut edit, position, out)?;
    }
    write(session, &edit, out)
}

/// Changes these songs, which are paths in the library.
pub fn edit(
    session: &Session,
    running: Running<Event, Option<Edit>>,
    songs: &[PathBuf],
    wishes: &Wishes,
    mode: Mode,
    out: &mut impl Write,
) -> anyhow::Result<Done> {
    let Some(mut edit) = session.wait(running, progress)? else {
        bail!("stopped before changing anything");
    };
    // Their positions in each album.
    let songs: Vec<Vec<usize>> = edit
        .albums
        .iter()
        .map(|album| songs.iter().filter_map(|path| album.song(path)).collect())
        .collect();
    apply(&mut edit, &songs, wishes)?;
    if !wishes.is_empty() {
        output::plan(out, &edit, true)?;
    }
    match mode {
        Mode::Show => return Ok(Done::default()),
        Mode::Yes => return write(session, &edit, out),
        Mode::Ask => {}
    }
    if wishes.is_empty() {
        output::tags(out, &edit, &songs)?;
        writeln!(
            out,
            "Enter changes like GENRE=Shoegaze. GENRE+=Dream pop adds a value, and GENRE= \
             removes the tag."
        )?;
    }
    loop {
        let question = "A change, [y] to write them, or [n] to stop: ";
        let answer = ask(question, out)?.unwrap_or_default();
        if is_yes(&answer) {
            return write(session, &edit, out);
        }
        let Some((name, value)) = answer.split_once('=') else {
            bail!("nothing changed");
        };
        if let Err(error) = change(&mut edit, &songs, name, value) {
            writeln!(out, "{error}")?;
            continue;
        }
        output::plan(out, &edit, true)?;
    }
}

fn apply(edit: &mut Edit, songs: &[Vec<usize>], wishes: &Wishes) -> anyhow::Result<()> {
    let cover = wishes.cover.as_deref().map(read_cover).transpose();
    let cover = cover.map_err(anyhow::Error::msg)?;
    let lyrics = wishes.lyrics.as_deref().map(read_lyrics).transpose();
    let lyrics = lyrics.map_err(anyhow::Error::msg)?;
    if lyrics.is_some() && songs.iter().map(Vec::len).sum::<usize>() != 1 {
        bail!("lyrics are for a single track");
    }
    let lyrics = lyrics.or(wishes.remove_lyrics.then(String::new));
    for (album, songs) in edit.albums.iter_mut().zip(songs) {
        for (name, _) in &wishes.set {
            let same = wishes.set.iter().filter(|(other, _)| other == name);
            let values: Vec<_> = same.map(|(_, value)| value.clone()).collect();
            album.set_tag(songs.iter().copied(), name, &values)?;
        }
        for name in &wishes.remove {
            album.set_tag(songs.iter().copied(), name, &[])?;
        }
        if let Some(lyrics) = &lyrics {
            let new = songs.iter().map(|&song| (song, lyrics.clone()));
            album.lyrics.extend(new);
        }
        if cover.is_some() {
            album.cover.clone_from(&cover);
        }
    }
    Ok(())
}

/// Does what someone has typed. `name` can end with a plus.
fn change(edit: &mut Edit, songs: &[Vec<usize>], name: &str, value: &str) -> anyhow::Result<()> {
    for (album, songs) in edit.albums.iter_mut().zip(songs) {
        for &song in songs {
            let (name, mut values) = match name.strip_suffix('+') {
                Some(name) => {
                    let tags = album.tags(song);
                    (name, tags.named(name.trim()).map(str::to_owned).collect())
                }
                None => (name, Vec::new()),
            };
            values.push(value.trim().to_owned());
            album.set_tag([song], name, &values)?;
        }
    }
    Ok(())
}

fn write(session: &Session, edit: &Edit, out: &mut impl Write) -> anyhow::Result<Done> {
    let plan = edit.plan();
    if plan.iter().all(|album| album.is_empty()) {
        writeln!(out, "There's nothing to change.")?;
        return Ok(Done::default());
    }
    let title = |album: usize| output::title(&edit.albums[album]);
    let done = session.wait(edit.run(&plan), |event| match event {
        RunEvent::Preparing { album } => title(*album),
        RunEvent::Prepared { done, total, .. } => format!("{done} of {total} songs are ready"),
        RunEvent::MovingIn { album } => format!("Writing {}", title(*album)),
    })?;
    output::summary(out, edit, &done.summary)?;
    Ok(done)
}

fn choose_release(
    session: &Session,
    edit: &mut Edit,
    position: usize,
    out: &mut impl Write,
) -> anyhow::Result<()> {
    loop {
        let album: &mut Album = &mut edit.albums[position];
        let found = &album.found;
        let matched = Matched {
            album: None,
            folder: found.folder.clone(),
            files: found.files.clone(),
            matches: found.matches.clone(),
            is_chosen: false,
        };
        human::editions(out, &matched, true)?;
        let question = "Which one is it? Enter its number, a link or words to search for, \
                        or [o] for the album's own tags: ";
        let answer = ask(question, out)?.context("nothing changed")?;
        let release = number(&answer, found.matches.candidates.len());
        match answer.as_str() {
            "" => continue,
            "o" => album.found.choose(None),
            _ if release.is_some() => album.found.choose(release),
            _ => {
                match session.wait(edit.look_up(position, answer), progress) {
                    Ok(album) => edit.albums[position] = album,
                    Err(error) => writeln!(out, "{error}")?,
                }
                continue;
            }
        }
        edit.albums[position] = session.wait(edit.details(position), progress)?;
        return Ok(());
    }
}
