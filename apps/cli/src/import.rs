//! Asks about new albums, and imports them.

use std::io::Write;
use std::path::PathBuf;

use anyhow::bail;
use recension_engine::core::import::{OnDuplicate, Question as Place};
use recension_engine::core::text::{count, printable};
use recension_engine::import::run::Event as RunEvent;
use recension_engine::import::{Album, Event, Import, Lyrics, Question, Status};
use recension_engine::matching::Matched;

use crate::output::{human, import as output};
use crate::session::{Session, ask, is_yes, scan_progress};

/// How much to do without asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Everything, except for what isn't clear.
    Yes,
    /// Only what someone says.
    Ask,
    /// Nothing at all.
    Show,
}

/// What someone wants to do next.
enum Next {
    /// Ask about the next thing.
    Continue,
    /// Nobody is there anymore.
    Stop,
}

pub fn run(
    session: &Session,
    folder: PathBuf,
    mode: Mode,
    all_tags: bool,
    remove_tags: &[String],
    out: &mut impl Write,
) -> anyhow::Result<()> {
    let running = session.engine().open_import(vec![folder]);
    let Some(mut import) = session.wait(running, progress)? else {
        bail!("stopped before importing anything");
    };
    output::problems(out, &import)?;
    let Some(albums) = session.wait(import.find_releases(), progress)? else {
        bail!("stopped before importing anything");
    };
    import.albums = albums;
    for album in &mut import.albums {
        let names = remove_tags.iter().map(|name| name.to_ascii_uppercase());
        album.removed = names.collect();
    }
    for position in 0..import.albums.len() {
        output::album(out, position, &import.albums[position])?;
        if mode == Mode::Ask
            && let Next::Stop = answer_questions(session, &mut import, position, out)?
        {
            bail!("nothing changed");
        }
    }

    loop {
        let plan = import.plan();
        output::plan(out, &import, &plan, all_tags)?;
        let ready = plan.albums.iter();
        let ready = ready.filter(|album| album.status == Status::Ready).count();
        if mode == Mode::Show {
            return Ok(());
        }
        if ready == 0 {
            bail!("there's nothing to import");
        }
        if mode == Mode::Yes {
            break;
        }
        let question = "Import this? Or enter an album's number to change its release. [y/N] ";
        let answer = ask(question, out)?.unwrap_or_default();
        if is_yes(&answer) {
            break;
        }
        let Some(position) = number(&answer, import.albums.len()) else {
            bail!("nothing changed");
        };
        import.albums[position].is_skipped = false;
        choose_release(session, &mut import, position, out)?;
        answer_questions(session, &mut import, position, out)?;
    }

    let plan = import.plan();
    let summary = session.wait(import.run(&plan), |event| {
        run_progress(event, |album| title(&import, album))
    })?;
    output::summary(out, &import, &summary)?;
    if summary.cancelled {
        bail!("stopped early, but finished what it says above");
    }
    if !summary.failures.is_empty() {
        let failed = count(summary.failures.len(), "album");
        bail!("couldn't import {failed}, and changed nothing for it");
    }
    Ok(())
}

/// What's happening to the library.
pub fn run_progress(event: &RunEvent, title: impl Fn(usize) -> String) -> String {
    match event {
        RunEvent::Preparing { album } => title(*album),
        RunEvent::Prepared { done, total, .. } => format!("{done} of {total} songs are ready"),
        RunEvent::MovingIn { album } => format!("Moving into the library: {}", title(*album)),
    }
}

fn title(import: &Import, album: usize) -> String {
    printable(&import.albums[album].title())
}

pub fn progress(event: &Event) -> String {
    match event {
        Event::Library(event) => format!("Library: {}", scan_progress(event)),
        Event::Reading(event) => scan_progress(event),
        Event::LookingUp { done, total, title } => {
            format!("{} of {total}: {}", done + 1, printable(title))
        }
    }
}

/// Reads a number that counts from 1, and returns the position.
pub fn number(answer: &str, count: usize) -> Option<usize> {
    let number: usize = answer.parse().ok()?;
    (1..=count).contains(&number).then(|| number - 1)
}

/// Goes on until everything about an album is decided.
fn answer_questions(
    session: &Session,
    import: &mut Import,
    position: usize,
    out: &mut impl Write,
) -> anyhow::Result<Next> {
    loop {
        let status = import.plan().albums.swap_remove(position).status;
        let Status::Undecided(questions) = status else {
            return Ok(Next::Continue);
        };
        let next = match &questions[0] {
            Question::Release(_) => choose_release(session, import, position, out)?,
            Question::Lyrics(song) => choose_lyrics(&mut import.albums[position], *song, out)?,
            Question::Place(Place::Duplicate(albums)) => {
                let albums = albums.clone();
                decide_about_duplicate(import, position, &albums, out)?
            }
            Question::Place(Place::ArtistFolder { new, existing }) => {
                choose_folder(&mut import.albums[position], new, existing, out)?
            }
        };
        if let Next::Stop = next {
            return Ok(Next::Stop);
        }
    }
}

fn choose_release(
    session: &Session,
    import: &mut Import,
    position: usize,
    out: &mut impl Write,
) -> anyhow::Result<Next> {
    loop {
        let album = &import.albums[position];
        let matched = Matched {
            album: None,
            folder: album.folder.clone(),
            files: album.files.clone(),
            matches: album.matches.clone(),
            is_chosen: false,
        };
        human::editions(out, &matched, true)?;
        let question = "Which one is it? Enter its number, a link or words to search for, \
                        [o] for the album's own tags, or [s] to skip it: ";
        let Some(answer) = ask(question, out)? else {
            return Ok(Next::Stop);
        };
        let release = number(&answer, album.matches.candidates.len());
        match answer.as_str() {
            "" => continue,
            "s" => {
                import.albums[position].is_skipped = true;
                return Ok(Next::Continue);
            }
            "o" => import.albums[position].choose(None),
            _ if release.is_some() => import.albums[position].choose(release),
            _ => {
                match session.wait(import.look_up(position, answer), progress) {
                    Ok(album) => import.albums[position] = album,
                    Err(error) => writeln!(out, "{error}")?,
                }
                continue;
            }
        }
        import.albums[position] = session.wait(import.details(position), progress)?;
        output::album(out, position, &import.albums[position])?;
        return Ok(Next::Continue);
    }
}

fn choose_lyrics(album: &mut Album, song: usize, out: &mut impl Write) -> anyhow::Result<Next> {
    let song = &mut album.songs[song];
    let Lyrics::Ask(versions) = &song.lyrics else {
        return Ok(Next::Continue);
    };
    writeln!(out, "{} has different lyrics:", human::path(&song.path))?;
    for (index, version) in versions.iter().enumerate() {
        writeln!(out, "\n{}.", index + 1)?;
        for line in version.lines() {
            writeln!(out, "   {}", printable(line))?;
        }
    }
    writeln!(out)?;
    loop {
        let Some(answer) = ask(
            "Which ones are right? Enter a number, or [n] for none: ",
            out,
        )?
        else {
            return Ok(Next::Stop);
        };
        song.lyrics = match number(&answer, versions.len()) {
            Some(version) => Lyrics::Own(versions[version].clone()),
            None if answer == "n" => Lyrics::None,
            None => continue,
        };
        return Ok(Next::Continue);
    }
}

fn decide_about_duplicate(
    import: &mut Import,
    position: usize,
    existing: &[usize],
    out: &mut impl Write,
) -> anyhow::Result<Next> {
    output::duplicates(out, import, position, existing)?;
    loop {
        let question = "[s]kip the new one, [k]eep both, or [r]eplace the old one? \
                        It would go to the trash: ";
        let Some(answer) = ask(question, out)? else {
            return Ok(Next::Stop);
        };
        import.albums[position].answers.duplicate = Some(match answer.as_str() {
            "s" | "skip" => OnDuplicate::Skip,
            "k" | "keep" => OnDuplicate::KeepBoth,
            "r" | "replace" => OnDuplicate::Replace,
            _ => continue,
        });
        return Ok(Next::Continue);
    }
}

fn choose_folder(
    album: &mut Album,
    new: &str,
    existing: &[String],
    out: &mut impl Write,
) -> anyhow::Result<Next> {
    writeln!(out, "The artist already has a folder with another name:")?;
    let names: Vec<_> = existing.iter().map(String::as_str).chain([new]).collect();
    for (index, name) in names.iter().enumerate() {
        let note = if index == existing.len() {
            " (new)"
        } else {
            ""
        };
        writeln!(out, "{}. {}{note}", index + 1, printable(name))?;
    }
    loop {
        let Some(answer) = ask("Which one should it be? Enter a number: ", out)? else {
            return Ok(Next::Stop);
        };
        if let Some(name) = number(&answer, names.len()) {
            album.answers.artist_folder = Some(names[name].to_owned());
            return Ok(Next::Continue);
        }
    }
}
