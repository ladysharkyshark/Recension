//! Runs commands.

use std::collections::{BTreeSet, HashSet};
use std::io::{self, IsTerminal, Write};
use std::slice;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use anyhow::{Context, bail};
use recension_engine::config::{Config, Folders};
use recension_engine::core::library::{Filter, Library};
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::text::{count, printable};
use recension_engine::edit::{Done, History};
use recension_engine::lossy::run;
use recension_engine::matching;
use recension_engine::scan::{Event, Options, Summary};
use recension_engine::{Engine, Running};

use crate::command::{Command, FIXABLE, Id, Target};
use crate::edit::{self, Wishes};
use crate::import::{self, Mode};
use crate::interrupt::Interrupt;
use crate::output::{self, human, json};

/// How often to look for Ctrl+C while something runs.
const PATIENCE: Duration = Duration::from_millis(100);

/// An engine, and the library as it was after the last scan.
pub struct Session {
    folders: Folders,
    config: Config,
    engine: Engine,
    interrupt: Interrupt,
    library: Option<Library>,
    history: History,
}

impl Session {
    pub fn new(folders: Folders, interrupt: Interrupt) -> anyhow::Result<Self> {
        let config = Config::load(&folders.config_file(), &folders)?;
        Ok(Self {
            engine: Engine::new(config.clone())?,
            config,
            folders,
            interrupt,
            library: None,
            history: History::default(),
        })
    }

    pub const fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn needs_first_scan(&self) -> anyhow::Result<bool> {
        Ok(self.engine.needs_first_scan()?)
    }

    /// Runs `command` and prints the result to `out`.
    pub fn run(&mut self, command: Command, out: &mut impl Write) -> anyhow::Result<()> {
        match command {
            Command::Scan { full } => {
                let summary = self.scan(Options { full })?;
                human::summary(out, &summary)?;
                if summary.cancelled {
                    bail!("stopped early, but kept what it had read so far");
                }
            }
            Command::Albums(listing) => {
                let library = self.library()?;
                let found = library.find(Filter {
                    text: &listing.text(),
                    problem: listing.problem,
                });
                if listing.json {
                    json::albums(out, library, &found)?;
                } else {
                    human::albums(out, library, &found)?;
                }
            }
            Command::Tracks(listing) => {
                let library = self.library()?;
                let found = library.find(Filter {
                    text: &listing.text(),
                    problem: listing.problem,
                });
                if listing.json {
                    json::tracks(out, library, &found)?;
                } else {
                    human::tracks(out, library, &found)?;
                }
            }
            Command::Show { id } => {
                let library = self.library()?;
                let missing = || format!("there is no {id}");
                match id {
                    Id::Album(position) => {
                        let album = library.albums().get(position).with_context(missing)?;
                        human::album(out, library, album)?;
                    }
                    Id::Track(position) => {
                        let track = library.tracks().get(position).with_context(missing)?;
                        human::track(out, track)?;
                    }
                }
            }
            Command::Match {
                target,
                again,
                all,
                json,
            } => self.find_releases(&target.join(" "), again, all, json, out)?,
            Command::Release { album, link, undo } => {
                let position = self.album(album)?;
                let library = self.library.as_ref().expect("it has the album");
                let running = if let Some(link) = link.filter(|_| !undo) {
                    self.engine.choose_release(library, position, link)
                } else {
                    self.engine.forget_release(library, position)?;
                    self.engine.match_album(library, position, false)
                };
                let matched = self.wait(running, matching_progress)?;
                human::editions(out, &matched, false)?;
            }
            Command::Sync { dry_run, yes } => self.sync(dry_run, yes, out)?,
            Command::Import {
                folder,
                care,
                tags,
                remove_tag,
                give_up,
            } => {
                self.library = None;
                if give_up {
                    self.engine.give_up_import()?;
                    writeln!(out, "Nothing is left of the interrupted import.")?;
                    return Ok(());
                }
                let folder = self.folders.expand(folder.join(" ").into());
                import::run(self, folder, care.mode(), tags, &remove_tag, out)?;
            }
            Command::Fix {
                targets,
                keep,
                tags,
                care,
            } => {
                self.library()?;
                let library = self.library.as_ref().expect("it was just loaded");
                let mut kinds = BTreeSet::new();
                let mut albums = Vec::new();
                for target in targets {
                    match target {
                        Target::Problem(kind) => drop(kinds.insert(kind)),
                        Target::Album(album) if album < library.albums().len() => {
                            albums.push(album);
                        }
                        Target::Album(album) => bail!("there is no {}", Id::Album(album)),
                    }
                }
                if albums.is_empty() {
                    let found = kinds.iter().flat_map(|&kind| {
                        let problem = Some(kind);
                        library.find(Filter { text: "", problem }).albums
                    });
                    albums = found.collect::<BTreeSet<_>>().into_iter().collect();
                }
                if kinds.is_empty() {
                    kinds.extend(FIXABLE);
                }
                if albums.is_empty() {
                    writeln!(out, "There's nothing to fix.")?;
                    return Ok(());
                }
                let running = self.engine.open_edit(library, &albums, kinds);
                self.library = None;
                let done = edit::fix(self, running, care.mode(), tags, &keep, out)?;
                self.changed(done)?;
            }
            Command::Edit {
                ids,
                set,
                remove,
                lyrics,
                remove_lyrics,
                cover,
                care,
            } => {
                self.library()?;
                let library = self.library.as_ref().expect("it was just loaded");
                let mut albums = BTreeSet::new();
                let mut songs = Vec::new();
                for id in ids {
                    let tracks = match id {
                        Id::Album(album) => library.albums().get(album).map(|album| {
                            let tracks = album.tracks.clone();
                            &library.tracks()[tracks]
                        }),
                        Id::Track(track) => library.tracks().get(track).map(slice::from_ref),
                    };
                    let tracks = tracks.with_context(|| format!("there is no {id}"))?;
                    albums.extend(tracks.iter().map(|track| track.album));
                    songs.extend(tracks.iter().map(|track| track.track.path.clone()));
                }
                let albums: Vec<_> = albums.into_iter().collect();
                let running = self.engine.open_edit(library, &albums, BTreeSet::new());
                self.library = None;
                let file = |words: Vec<String>| {
                    let path = (!words.is_empty()).then(|| words.join(" ").into());
                    path.map(|path| self.folders.expand(path))
                };
                let wishes = Wishes {
                    set,
                    remove,
                    lyrics: file(lyrics),
                    remove_lyrics,
                    cover: file(cover),
                };
                let done = edit::edit(self, running, &songs, &wishes, care.mode(), out)?;
                self.changed(done)?;
            }
            Command::Convert { ids, care } => self.convert(&ids, care.mode(), out)?,
            Command::Config { change } => {
                if let Some(change) = change {
                    let file = self.folders.config_file();
                    self.config = Config::change(&file, &self.folders, &change.into())?;
                    let library = self.engine.config().library.clone();
                    self.engine = Engine::new(self.config.clone())?;
                    self.library = None;
                    if self.config.library != library {
                        self.history = History::default();
                    }
                }
                human::settings(out, &self.config)?;
            }
            Command::Problems { json } => {
                let library = self.library()?;
                let counts = ProblemKind::ALL.map(|kind| (kind, library.count(kind)));
                if json {
                    json::problems(out, &counts)?;
                } else {
                    human::problems(out, &counts)?;
                }
            }
        }
        Ok(())
    }

    /// Remembers how to undo a change, even if it only worked for some albums.
    fn changed(&mut self, done: Done) -> anyhow::Result<()> {
        self.history.add(done.undo);
        if done.summary.cancelled {
            bail!("stopped early, but finished what it says above");
        }
        if !done.summary.failures.is_empty() {
            let failed = done.summary.failures.len();
            let them = if failed == 1 { "it" } else { "them" };
            let failed = count(failed, "album");
            bail!("couldn't change {failed}, and left {them} unchanged");
        }
        Ok(())
    }

    /// Takes back the last change.
    pub fn undo(&mut self, out: &mut impl Write) -> anyhow::Result<()> {
        let Some(undo) = self.history.last() else {
            bail!("there's nothing to undo");
        };
        let titles: Vec<_> = undo.titles().map(printable).collect();
        self.library = None;
        let describe = |_: &recension_engine::import::run::Event| "Undoing".to_owned();
        let done = self.wait(self.engine.undo(undo), describe)?;
        if done.summary.cancelled {
            // Whatever has changed doesn't fit anymore, and the engine sees that.
            writeln!(out, "Stopped early.")?;
        }
        for &album in &done.summary.imported {
            writeln!(out, "Undid the changes to {}", titles[album])?;
        }
        for (album, error) in &done.summary.failures {
            let error = printable(error);
            writeln!(
                out,
                "Couldn't undo the changes to {}: {error}",
                titles[*album]
            )?;
        }
        self.history.undone(&done);
        Ok(())
    }

    /// Finds the releases of all albums, or of those in `target`.
    fn find_releases(
        &mut self,
        target: &str,
        again: bool,
        all: bool,
        json: bool,
        out: &mut impl Write,
    ) -> anyhow::Result<()> {
        if target.is_empty() {
            self.library()?;
            let running = self.engine.match_missing(again);
            let summary = self.wait(running, matching_progress)?;
            let library = self.library.as_ref().expect("it was just loaded");
            let picks = self.engine.picks(library)?;
            if json {
                json::picks(out, library, &picks, &summary)?;
            } else {
                human::picks(out, library, &picks, &summary)?;
            }
            if summary.cancelled {
                bail!("stopped early, but kept what it had found so far");
            }
            return Ok(());
        }
        let results = if let Ok(id) = target.parse() {
            let position = self.album(id)?;
            let library = self.library.as_ref().expect("it has the album");
            let running = self.engine.match_album(library, position, again);
            vec![self.wait(running, matching_progress)?]
        } else {
            let folder = self.folders.expand(target.into());
            self.wait(self.engine.match_folder(folder, again), matching_progress)?
        };
        if json {
            json::editions(out, &results)?;
        } else {
            for (index, matched) in results.iter().enumerate() {
                if index > 0 {
                    writeln!(out)?;
                }
                human::editions(out, matched, all)?;
            }
        }
        Ok(())
    }

    /// The position of this album, if it's one and exists.
    fn album(&mut self, id: Id) -> anyhow::Result<usize> {
        let library = self.library()?;
        match id {
            Id::Album(position) if position < library.albums().len() => Ok(position),
            Id::Album(_) => bail!("there is no {id}"),
            Id::Track(_) => bail!("{id} is a track, but this needs an album"),
        }
    }

    fn library(&mut self) -> anyhow::Result<&Library> {
        if self.library.is_none() {
            if self.needs_first_scan()? {
                bail!("nothing has been scanned yet, so do a scan first");
            }
            self.library = Some(self.engine.library()?);
        }
        Ok(self.library.as_ref().expect("it was just loaded"))
    }

    fn scan(&mut self, options: Options) -> anyhow::Result<Summary> {
        // Even a scan that fails halfway may have saved something.
        self.library = None;
        self.wait(self.engine.scan(options), scan_progress)
    }

    fn sync(&mut self, dry_run: bool, yes: bool, out: &mut impl Write) -> anyhow::Result<()> {
        self.library = None;
        let Some(prepared) = self.wait(self.engine.plan_lossy(), scan_progress)? else {
            bail!("stopped before changing anything");
        };
        human::summary(out, prepared.scan())?;
        human::plan(out, prepared.plan(), dry_run)?;
        let doubts = prepared.doubts();
        for doubt in &doubts {
            writeln!(out, "{doubt}")?;
        }
        if dry_run || prepared.plan().actions.is_empty() {
            return Ok(());
        }
        if yes && !doubts.is_empty() {
            bail!("nothing changed. Run it without --yes to decide about this");
        }
        let is_sure = yes
            || (confirm("Continue?", out)?
                && (doubts.is_empty() || confirm("Are you sure?", out)?));
        if !is_sure {
            bail!("nothing changed");
        }

        let summary = self.wait(prepared.run(), |event: &run::Event| {
            format!("{} of {} files", event.done, event.total)
        })?;
        human::lossy_summary(out, &summary)?;
        if summary.cancelled {
            bail!("stopped early, and the next sync continues");
        }
        if !summary.failures.is_empty() {
            bail!("the next sync tries again what failed");
        }
        Ok(())
    }

    fn convert(&mut self, ids: &[Id], mode: Mode, out: &mut impl Write) -> anyhow::Result<()> {
        // The scan can change what the IDs mean, but not the paths.
        let mut wanted = HashSet::new();
        for id in ids {
            let library = self.library()?;
            let tracks = match *id {
                Id::Album(position) => library.albums().get(position).map(|a| a.tracks.clone()),
                Id::Track(position) => Some(position..position + 1),
            };
            let tracks = tracks.and_then(|tracks| library.tracks().get(tracks));
            let tracks = tracks.with_context(|| format!("there is no {id}"))?;
            wanted.extend(tracks.iter().map(|track| track.track.path.clone()));
        }
        let wanted = (!ids.is_empty()).then_some(wanted);

        self.library = None;
        let Some(prepared) = self.wait(self.engine.plan_convert(wanted), scan_progress)? else {
            bail!("stopped before changing anything");
        };
        output::convert::plan(out, &prepared)?;
        if mode == Mode::Show || prepared.albums().is_empty() {
            return Ok(());
        }
        if mode == Mode::Ask && !confirm("Convert this?", out)? {
            bail!("nothing changed");
        }
        let summary = self.wait(prepared.run(), |event| {
            import::run_progress(event, |album| prepared.title(&prepared.albums()[album]))
        })?;
        output::convert::summary(out, &prepared, &summary)?;
        if summary.cancelled {
            bail!("stopped early, but finished what it says above");
        }
        if !summary.failures.is_empty() {
            let failed = count(summary.failures.len(), "album");
            bail!("couldn't convert {failed}, and changed nothing for it");
        }
        Ok(())
    }

    /// Shows the progress of something until it's done. Ctrl+C cancels it.
    pub fn wait<E, T>(
        &self,
        running: Running<E, T>,
        describe: impl Fn(&E) -> String,
    ) -> anyhow::Result<T> {
        let ctrl_c = self.interrupt.catch();
        let mut progress = Progress::new();
        loop {
            match running.events().recv_timeout(PATIENCE) {
                Ok(event) => {
                    // Only the newest event matters.
                    let newest = running.events().try_iter().last().unwrap_or(event);
                    progress.show(&describe(&newest));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if ctrl_c.is_caught() {
                running.cancel();
            }
        }
        drop(progress);
        Ok(running.finish()?)
    }
}

pub fn scan_progress(event: &Event) -> String {
    match event {
        Event::Listing { files } => format!("Found {files} files"),
        Event::Reading { done, total, .. } => format!("Read {done} of {total} files"),
    }
}

fn matching_progress(event: &matching::Event) -> String {
    match event {
        matching::Event::Reading(event) => scan_progress(event),
        matching::Event::Searching { done, total, title } => {
            let title = printable(title.as_deref().unwrap_or("an album without a title"));
            format!("{} of {total}: {title}", done + 1)
        }
    }
}

/// Asks a question. Anything but a yes is a no, including the end of the input.
fn confirm(question: &str, out: &mut impl Write) -> io::Result<bool> {
    let answer = ask(&format!("{question} [y/N] "), out)?;
    Ok(answer.is_some_and(|answer| is_yes(&answer)))
}

pub fn is_yes(answer: &str) -> bool {
    answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes")
}

/// Asks for a line of text. Returns `None` at the end of the input.
pub fn ask(question: &str, out: &mut impl Write) -> io::Result<Option<String>> {
    write!(out, "{question}")?;
    out.flush()?;
    let mut answer = String::new();
    let size = io::stdin().read_line(&mut answer)?;
    if !answer.ends_with('\n') {
        writeln!(out)?;
    }
    Ok((size > 0).then(|| answer.trim().to_owned()))
}

/// A line that keeps changing, if there's a terminal to show it on.
struct Progress {
    is_shown: bool,
}

impl Progress {
    /// Goes to the start of the line and clears it.
    const CLEAR: &str = "\r\x1b[K";

    fn new() -> Self {
        Self {
            is_shown: io::stderr().is_terminal(),
        }
    }

    fn show(&mut self, text: &str) {
        if self.is_shown {
            eprint!("{}{text}", Self::CLEAR);
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        if self.is_shown {
            eprint!("{}", Self::CLEAR);
        }
    }
}
