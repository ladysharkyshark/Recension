//! Recension on the command line: one command at a time, or a prompt.
//!
//! This only parses commands and prints. The engine does everything else.
#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::process::ExitCode;

use clap::Parser;
use recension_engine::Engine;
use recension_engine::config::{Config, Folders};

mod command;
mod interrupt;
mod output;
mod prompt;
mod session;

use interrupt::Interrupt;
use session::Session;

/// Looks after your music library.
///
/// Without a command, it opens a prompt.
#[derive(Parser)]
#[command(name = "recension", version)]
struct Args {
    #[command(subcommand)]
    command: Option<command::Command>,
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
    let config = Config::load(&folders.config_file(), &folders)?;
    let mut session = Session::new(Engine::new(config)?, Interrupt::new()?);
    let mut out = io::BufWriter::new(io::stdout().lock());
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
