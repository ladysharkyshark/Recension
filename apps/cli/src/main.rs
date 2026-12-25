//! Recension on the command line: one command at a time, or a prompt.
//!
//! This only parses commands and prints. The engine does everything else.
#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::process::ExitCode;

use clap::Parser;
use recension_engine::config::{Config, Folders};

mod command;
mod edit;
mod import;
mod interrupt;
mod output;
mod prompt;
mod session;

use command::Command;
use interrupt::Interrupt;
use output::human;
use session::Session;

/// Looks after your music library.
///
/// Without a command, it opens a prompt.
#[derive(Parser)]
#[command(name = "recension", version)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        // Whoever was reading has seen enough, like in `recension tracks | head`.
        Err(error) if is_broken_pipe(&error) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("recension: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> anyhow::Result<()> {
    let folders = Folders::from_env()?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    // This one has to work without settings, or with mistakes in them.
    if let Some(Command::Config {
        change: Some(change),
    }) = args.command
    {
        let config = Config::change(&folders.config_file(), &folders, &change.into())?;
        human::settings(&mut out, &config)?;
        return Ok(out.flush()?);
    }
    let mut session = Session::new(folders, Interrupt::new()?)?;
    match args.command {
        Some(command) => session.run(command, &mut out)?,
        None => prompt::run(&mut session, &mut out)?,
    }
    Ok(out.flush()?)
}

fn is_broken_pipe(error: &anyhow::Error) -> bool {
    let kind = |error: &io::Error| error.kind() == io::ErrorKind::BrokenPipe;
    error.downcast_ref().is_some_and(kind)
}
