//! Runs commands.

use std::io::{self, IsTerminal, Write};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use anyhow::{Context, bail};
use recension_engine::Engine;
use recension_engine::config::{Config, Folders};
use recension_engine::core::library::{Filter, Library};
use recension_engine::core::problem::ProblemKind;
use recension_engine::scan::{Event, Options, Summary};

use crate::command::{Command, Id};
use crate::interrupt::Interrupt;
use crate::output::{human, json};

/// How often to look for Ctrl+C during a scan.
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
        let ctrl_c = self.interrupt.catch();
        let scan = self.engine.scan(options);
        let mut progress = Progress::new();
        loop {
            match scan.events().recv_timeout(PATIENCE) {
                // Only the newest event matters.
                Ok(event) => progress.show(&scan.events().try_iter().last().unwrap_or(event)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if ctrl_c.is_caught() {
                scan.cancel();
            }
        }
        drop(progress);
        Ok(scan.finish()?)
    }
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

    fn show(&mut self, event: &Event) {
        if !self.is_shown {
            return;
        }
        match event {
            Event::Listing { files } => eprint!("{}Found {files} files", Self::CLEAR),
            Event::Reading { done, total, .. } => {
                eprint!("{}Read {done} of {total} files", Self::CLEAR);
            }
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
