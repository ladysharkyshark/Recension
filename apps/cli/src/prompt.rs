//! The interactive session, with one-letter commands like in `fdisk`.

use std::io::Write;

use clap::{Parser, Subcommand};
use rustyline::error::ReadlineError;
use rustyline::{Config, DefaultEditor};

use crate::command::Command;
use crate::session::Session;

const HELP: &str = "\
  s          look for new and changed files
  a [WORDS]  list albums
  t [WORDS]  list tracks
  w ID       show everything about an album or a track, like: w a12
  p          count problems
  m [ID]     find the releases of all albums that have none, or of one album
  r ID LINK  choose an album's release, with a link from MusicBrainz
  i FOLDER   bring new albums into the library, after asking
  f WHAT     fix lyrics, cover, mbid or tags, after asking, like: f lyrics a12
  e ID       change the tags of an album or a track, after asking
  u          undo the last change of e or f
  y          update the lossy copy, after asking
  c          show the settings, or change one, like: c theme dark
  h          this list
  q          quit

Lists can be limited to a problem, like: t beatles -p lyrics
For all options of a command, add --help.
";

/// One line at the prompt.
#[derive(Parser)]
#[command(multicall = true, disable_help_subcommand = true)]
struct Line {
    #[command(subcommand)]
    command: PromptCommand,
}

#[derive(Subcommand)]
enum PromptCommand {
    #[command(flatten)]
    Shared(Command),
    /// Undo the last change that `fix` or `edit` made
    #[command(visible_alias = "u")]
    Undo,
    /// List the commands
    #[command(visible_alias = "h")]
    Help,
    /// Leave
    #[command(visible_alias = "q")]
    Quit,
}

/// Runs commands until the user quits.
pub fn run(session: &mut Session, out: &mut impl Write) -> anyhow::Result<()> {
    writeln!(out, "Recension. Type h for help.")?;
    if session.needs_first_scan()? {
        writeln!(out, "Nothing has been scanned yet. Type s to start.")?;
    }
    let config = Config::builder().auto_add_history(true).build();
    let mut editor = DefaultEditor::with_config(config)?;
    loop {
        out.flush()?;
        let line = match editor.readline("> ") {
            Ok(line) => line,
            Err(ReadlineError::Interrupted) => continue,
            Err(ReadlineError::Eof) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        // There's no quoting, so that apostrophes just work.
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        let result = match Line::try_parse_from(words).map(|line| line.command) {
            Ok(PromptCommand::Shared(command)) => session.run(command, out),
            Ok(PromptCommand::Undo) => session.undo(out),
            Ok(PromptCommand::Help) => Ok(out.write_all(HELP.as_bytes())?),
            Ok(PromptCommand::Quit) => return Ok(()),
            Err(error) => Ok(error.print()?),
        };
        if let Err(error) = result {
            if crate::is_broken_pipe(&error) {
                return Err(error);
            }
            out.flush()?;
            eprintln!("{error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_commands_make_sense_to_clap() {
        Line::command().debug_assert();
        crate::Args::command().debug_assert();
    }
}
