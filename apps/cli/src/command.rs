//! What can be asked for.

use std::str::FromStr;

use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{ArgAction, Args, Subcommand};
use recension_engine::config::{Change, FirstPage, Theme};
use recension_engine::core::problem::ProblemKind;
use recension_engine::matching::Link;

use crate::import::Mode;

/// The problems that [`Command::Fix`] can do something about.
pub const FIXABLE: [ProblemKind; 4] = [
    ProblemKind::Lyrics,
    ProblemKind::Cover,
    ProblemKind::MusicBrainz,
    ProblemKind::Tags,
];

/// The commands that work both in the shell and at the prompt.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Look for new and changed files
    #[command(visible_alias = "s")]
    Scan {
        /// Read every file again, even if it looks unchanged
        #[arg(long)]
        full: bool,
    },
    /// List albums
    #[command(visible_alias = "a")]
    Albums(Listing),
    /// List tracks
    #[command(visible_alias = "t")]
    Tracks(Listing),
    /// Show everything about an album or a track
    #[command(visible_alias = "w")]
    Show {
        /// The ID from a list, like a12 or t345. The next scan can change it
        id: Id,
    },
    /// Count what's missing or wrong
    #[command(visible_alias = "p")]
    Problems {
        /// Print JSON for scripts
        #[arg(long)]
        json: bool,
    },
    /// Update the lossy copy for your phone
    ///
    /// This scans the library, shows what has to change, and asks before doing it.
    #[command(visible_alias = "y")]
    Sync {
        /// Only list the changes
        #[arg(long, short = 'n')]
        dry_run: bool,
        /// Don't ask, unless something looks wrong
        #[arg(long, short, conflicts_with = "dry_run")]
        yes: bool,
    },
    /// Bring new albums into the library
    ///
    /// This finds their releases, credits, lyrics and covers, asks about what isn't
    /// clear, and shows every new file before doing anything. The new files are in the
    /// library, and yours stay as they are.
    #[command(visible_alias = "i")]
    Import {
        /// A folder with new music. It can have several albums in it
        // The prompt splits it at spaces.
        #[arg(value_name = "FOLDER", required_unless_present = "give_up")]
        folder: Vec<String>,
        #[command(flatten)]
        care: Care,
        /// Show all new tags, not only those that replace others
        #[arg(long)]
        tags: bool,
        /// Remove this tag from all songs, unless the release has it. Can be repeated
        #[arg(long, value_name = "NAME")]
        remove_tag: Vec<String>,
        /// Undo an interrupted import that can't be finished
        #[arg(long, conflicts_with_all = ["folder", "dry_run", "yes", "tags", "remove_tag"])]
        give_up: bool,
    },
    /// Fix what's missing or wrong in the library
    ///
    /// This looks for lyrics, covers and MusicBrainz releases, and shows every change
    /// before doing anything. The sound of your music stays the same.
    #[command(visible_alias = "f")]
    Fix {
        /// Any of lyrics, cover, mbid and tags, and IDs of albums like a12. Without a
        /// problem, it fixes all of them. Without an album, it fixes all that need it
        #[arg(required = true, value_name = "PROBLEM OR ALBUM")]
        targets: Vec<Target>,
        /// Don't change this tag. Can be repeated
        #[arg(long, value_name = "NAME")]
        keep: Vec<String>,
        /// Show all new tags, not only those that replace others
        #[arg(long)]
        tags: bool,
        #[command(flatten)]
        care: Care,
    },
    /// Change the tags, lyrics or cover of albums or tracks
    ///
    /// Without any changes, it asks for them. It shows everything before writing it.
    #[command(visible_alias = "e")]
    Edit {
        /// IDs of albums or tracks, like a12 or t345
        #[arg(required = true, value_name = "ID")]
        ids: Vec<Id>,
        /// Set a tag. Repeat it with the same name for several values
        #[arg(long, value_name = "NAME=VALUE", value_parser = assignment)]
        set: Vec<(String, String)>,
        /// Remove a tag. Can be repeated
        #[arg(long, value_name = "NAME")]
        remove: Vec<String>,
        /// Use the lyrics in this file, for a single track
        // The prompt splits it at spaces.
        #[arg(long, value_name = "FILE", num_args = 1.., conflicts_with = "remove_lyrics")]
        lyrics: Vec<String>,
        /// Remove the lyrics
        #[arg(long)]
        remove_lyrics: bool,
        /// Use this image as the cover
        #[arg(long, value_name = "FILE", num_args = 1..)]
        cover: Vec<String>,
        #[command(flatten)]
        care: Care,
    },
    /// Make songs in the library 16-bit FLAC files at 44.1 or 48 kHz
    ///
    /// This scans the library, shows what would change, and asks before doing it. Lossy
    /// songs like MP3s always stay the way they are. The old files go to the trash, so the
    /// space only gets free once you empty it. If it isn't enough for everything, do that
    /// and convert again.
    #[command(visible_alias = "v")]
    Convert {
        /// Only convert these albums or tracks, like a12 or t345
        #[arg(value_name = "ID")]
        ids: Vec<Id>,
        #[command(flatten)]
        care: Care,
    },
    /// Find out which MusicBrainz releases albums are
    ///
    /// Without an album, this looks for all that have no release yet. It remembers
    /// what it finds. To write it into the files, use `fix mbid`.
    #[command(visible_alias = "m")]
    Match {
        /// An ID like a12, or any folder with music. Shows the editions, and compares
        /// the tracks with the best one
        // The prompt splits it at spaces.
        #[arg(value_name = "ALBUM OR FOLDER")]
        target: Vec<String>,
        /// Search again instead of using what was found earlier
        #[arg(long)]
        again: bool,
        /// Show all editions, not only the best ones
        #[arg(long, requires = "target")]
        all: bool,
        /// Print JSON for scripts
        #[arg(long)]
        json: bool,
    },
    /// Choose the release of an album yourself
    #[command(visible_alias = "r")]
    Release {
        /// The album's ID from a list, like a12
        album: Id,
        /// A link from MusicBrainz to a release, or to a release group to leave the
        /// edition open
        #[arg(value_parser = link, required_unless_present = "undo")]
        link: Option<Link>,
        /// Go back to the automatic choice
        #[arg(long, conflicts_with = "link")]
        undo: bool,
    },
    /// Show or change the settings
    #[command(visible_alias = "c")]
    Config {
        #[command(subcommand)]
        change: Option<ConfigChange>,
    },
}

/// The settings that can be changed.
#[derive(Debug, Subcommand)]
pub enum ConfigChange {
    /// Set the folder with your music
    Library {
        /// The full path. It can start with ~
        // The prompt splits it at spaces.
        #[arg(required = true, value_name = "FOLDER")]
        folder: Vec<String>,
    },
    /// Set what the window starts with
    FirstPage {
        #[arg(value_parser = named(FirstPage::ALL, FirstPage::name))]
        page: FirstPage,
    },
    /// Set the window's colours
    Theme {
        #[arg(value_parser = named(Theme::ALL, Theme::name))]
        theme: Theme,
    },
    /// Set the folder for the lossy copy
    LossyCopy {
        /// The full path. It can start with ~, and has to exist
        #[arg(required = true, value_name = "FOLDER")]
        folder: Vec<String>,
    },
    /// Set how good songs in the lossy copy are
    LossyBitrate {
        /// The average for stereo, in kbit/s. A new one means encoding everything
        /// again
        #[arg(value_name = "KBIT/S")]
        bitrate: u16,
    },
    /// Set how imported songs are named
    NameTemplate {
        /// Like $AlbumArtist/{($OriginalReleaseYear) }$AlbumTitle/$TrackPosition -
        /// $TrackTitle. What's in braces is left out if the song doesn't have it
        // The prompt splits it at spaces.
        #[arg(required = true, value_name = "TEMPLATE")]
        template: Vec<String>,
    },
    /// Set whether imported files go to the trash afterwards
    TrashOriginals {
        #[arg(action = ArgAction::Set, value_name = "true OR false")]
        trash: bool,
    },
    /// Set the countries whose releases to prefer if several fit equally well
    Countries {
        /// Two-letter codes like US or JP. XW is the whole world. Without any, the
        /// earliest release wins
        #[arg(value_name = "CODE")]
        countries: Vec<String>,
    },
}

fn link(text: &str) -> Result<Link, &'static str> {
    Link::parse(text).ok_or("a link looks like https://musicbrainz.org/release/…")
}

impl From<ConfigChange> for Change {
    fn from(change: ConfigChange) -> Self {
        match change {
            ConfigChange::Library { folder } => Self::Library(folder.join(" ").into()),
            ConfigChange::FirstPage { page } => Self::FirstPage(page),
            ConfigChange::Theme { theme } => Self::Theme(theme),
            ConfigChange::LossyCopy { folder } => Self::LossyCopy(folder.join(" ").into()),
            ConfigChange::LossyBitrate { bitrate } => Self::LossyBitrate(bitrate),
            ConfigChange::NameTemplate { template } => Self::NameTemplate(template.join(" ")),
            ConfigChange::TrashOriginals { trash } => Self::TrashOriginals(trash),
            ConfigChange::Countries { countries } => Self::Countries(countries),
        }
    }
}

/// How much to do without asking.
#[derive(Args, Clone, Copy, Debug)]
pub struct Care {
    /// Only show what would happen
    #[arg(long, short = 'n')]
    dry_run: bool,
    /// Don't ask. Leaves out what isn't clear
    #[arg(long, short, conflicts_with = "dry_run")]
    yes: bool,
}

impl Care {
    pub const fn mode(self) -> Mode {
        if self.dry_run {
            Mode::Show
        } else if self.yes {
            Mode::Yes
        } else {
            Mode::Ask
        }
    }
}

/// Something to fix, or where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Problem(ProblemKind),
    Album(usize),
}

impl FromStr for Target {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Some(kind) = FIXABLE.into_iter().find(|kind| kind.name() == text) {
            return Ok(Self::Problem(kind));
        }
        match text.parse() {
            Ok(Id::Album(position)) => Ok(Self::Album(position)),
            _ => {
                let kinds = FIXABLE.map(ProblemKind::name).join(", ");
                Err(format!("this can be one of {kinds}, or an album like a12"))
            }
        }
    }
}

/// Reads something like `GENRE=Shoegaze`.
fn assignment(text: &str) -> Result<(String, String), &'static str> {
    let (name, value) = text
        .split_once('=')
        .ok_or("a tag looks like GENRE=Shoegaze")?;
    Ok((name.to_owned(), value.to_owned()))
}

/// What to list, and how.
#[derive(Args, Debug)]
pub struct Listing {
    /// Words to search for in titles, artists and albums
    query: Vec<String>,
    /// Only list what has this kind of problem
    #[arg(long, short, value_name = "KIND", value_parser = named(ProblemKind::ALL, ProblemKind::name))]
    pub problem: Option<ProblemKind>,
    /// Print JSON for scripts
    #[arg(long)]
    pub json: bool,
}

impl Listing {
    pub fn text(&self) -> String {
        self.query.join(" ")
    }
}

/// Accepts one of `choices` by name.
fn named<T: Copy + Send + Sync + 'static, const N: usize>(
    choices: [T; N],
    name: fn(T) -> &'static str,
) -> impl TypedValueParser<Value = T> {
    PossibleValuesParser::new(choices.map(name)).map(move |chosen| {
        choices
            .into_iter()
            .find(|&choice| name(choice) == chosen)
            .expect("the parser only allows these")
    })
}

/// A position in the library's lists. People see it starting from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Id {
    Album(usize),
    Track(usize),
}

impl FromStr for Id {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let error = "an ID looks like a12 or t345";
        let (kind, number) = text.split_at_checked(1).ok_or(error)?;
        let number: usize = number.parse().map_err(|_| error)?;
        let position = number.checked_sub(1).ok_or(error)?;
        match kind {
            "a" => Ok(Self::Album(position)),
            "t" => Ok(Self::Track(position)),
            _ => Err(error),
        }
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Album(position) => format!("a{}", position + 1),
            Self::Track(position) => format!("t{}", position + 1),
        };
        f.pad(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_start_at_one() {
        assert_eq!("a1".parse(), Ok(Id::Album(0)));
        assert_eq!("t345".parse(), Ok(Id::Track(344)));
        assert_eq!(Id::Track(344).to_string(), "t345");
        for wrong in ["", "a", "a0", "12", "x1", "a-1", "é1"] {
            assert!(wrong.parse::<Id>().is_err(), "{wrong}");
        }
    }
}
