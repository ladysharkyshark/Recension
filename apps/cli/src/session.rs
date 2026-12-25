//! Runs commands.

use std::collections::HashSet;
use std::io::{self, IsTerminal, Write};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use anyhow::{Context, bail};
use recension_engine::config::{Config, Folders};
use recension_engine::core::library::{Filter, Library};
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::text::{count, printable};
use recension_engine::lossy::run;
use recension_engine::matching;
use recension_engine::scan::{Event, Options, Summary};
use recension_engine::{Engine, Running};

use crate::command::{Command, Id};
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
                dry_run,
                yes,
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
                let mode = if dry_run {
                    Mode::Show
                } else if yes {
                    Mode::Yes
                } else {
                    Mode::Ask
                };
                import::run(self, folder, mode, tags, &remove_tag, out)?;
            }
            Command::Convert { ids, dry_run, yes } => self.convert(&ids, dry_run, yes, out)?,
            Command::Config { change } => {
                if let Some(change) = change {
                    let file = self.folders.config_file();
                    self.config = Config::change(&file, &self.folders, &change.into())?;
                    self.engine = Engine::new(self.config.clone())?;
                    self.library = None;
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

    fn convert(
        &mut self,
        ids: &[Id],
        dry_run: bool,
        yes: bool,
        out: &mut impl Write,
    ) -> anyhow::Result<()> {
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
        if dry_run || prepared.albums().is_empty() {
            return Ok(());
        }
        if !yes && !confirm("Convert this?", out)? {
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
