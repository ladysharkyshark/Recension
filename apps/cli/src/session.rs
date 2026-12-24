//! Runs commands.

use std::io::{self, IsTerminal, Write};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use anyhow::{Context, bail};
use recension_engine::config::{Config, Folders};
use recension_engine::core::library::{Filter, Library};
use recension_engine::core::problem::ProblemKind;
use recension_engine::lossy::run;
use recension_engine::scan::{Event, Options, Summary};
use recension_engine::{Engine, Running};

use crate::command::{Command, Id};
use crate::interrupt::Interrupt;
use crate::output::{human, json};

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
            Command::Sync { dry_run, yes } => self.sync(dry_run, yes, out)?,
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

    /// Shows the progress of something until it's done. Ctrl+C cancels it.
    fn wait<E, T>(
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

fn scan_progress(event: &Event) -> String {
    match event {
        Event::Listing { files } => format!("Found {files} files"),
        Event::Reading { done, total, .. } => format!("Read {done} of {total} files"),
    }
}

/// Asks a question. Anything but a yes is a no, including the end of the input.
fn confirm(question: &str, out: &mut impl Write) -> io::Result<bool> {
    write!(out, "{question} [y/N] ")?;
    out.flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if !answer.ends_with('\n') {
        writeln!(out)?;
    }
    let answer = answer.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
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
