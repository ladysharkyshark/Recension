//! What files in the library are called.
//!
//! A [`Template`] turns tags into a path:
//!
//! ```
//! use recension_core::names::Naming;
//! use recension_core::tags::Tags;
//!
//! let mut tags = Tags::default();
//! tags.set("ALBUMARTIST", ["AC/DC"]);
//! tags.set("ALBUM", ["Who Made Who"]);
//! tags.set("TITLE", ["Who Made Who"]);
//! tags.set("TRACKNUMBER", ["1"]);
//!
//! let name = Naming::default().name(&tags).unwrap();
//! assert_eq!(name.path.to_str(), Some("AC∕DC/Who Made Who/01 - Who Made Who"));
//! ```

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use unicode_normalization::UnicodeNormalization;

use crate::file::is_disc_folder;
use crate::tags::{Key, Tags};
use crate::text::printable;

/// Artist, album and song, like in `Danny Brown/(2016) Atrocity Exhibition/Disc
/// 01/01 - Downward Spiral`.
pub const DEFAULT_TEMPLATE: &str = "$AlbumArtist/{($OriginalReleaseYear) }$AlbumTitle/\
     {Disc $DiscNumber$IsMultiDisc/}$TrackPosition - $TrackTitle";

/// Lookalikes for characters that cause trouble on phones or in shells.
pub const DEFAULT_REPLACEMENTS: &[(&str, &str)] = &[
    ("<3", "♥"),
    ("&", "＆"),
    ("*", "∗"),
    (":", "꞉"),
    ("!", "ǃ"),
    ("?", "？"),
    ("#", "♯"),
    ("@", "＠"),
    ("%", "⁒"),
    ("\"", "＂"),
    ("\\", "＼"),
    ("|", "｜"),
    ("<", "＜"),
    (">", "＞"),
];

/// Looks like a slash, but doesn't separate folders.
const SLASH: &str = "\u{2215}";

/// How many bytes the name of a file or folder can have. Most file systems allow
/// 255, and this leaves space for an extension.
const LONGEST: usize = 240;

/// A pattern for paths.
///
/// | In the pattern | Meaning |
/// |---|---|
/// | `$Name` or `$(Name)` | The value of a [`Variable`] |
/// | `{...}` | Left out if a variable in it has no value |
/// | `/` | Separates folders |
/// | `\` | Takes the next character literally |
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Variable(Variable),
    Optional(Vec<Part>),
}

/// Something about a song that can be in its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(missing_docs, reason = "most names say it")]
pub enum Variable {
    AlbumArtist,
    AlbumTitle,
    DiscNumber,
    DiscTotal,
    /// Empty, but only has a value if there are several discs.
    IsMultiDisc,
    OriginalReleaseDate,
    OriginalReleaseDay,
    OriginalReleaseMonth,
    OriginalReleaseYear,
    /// `Explicit` or `Clean`.
    ParentalAdvisory,
    ReleaseDate,
    ReleaseYear,
    TrackArtist,
    TrackPosition,
    TrackTitle,
}

impl Variable {
    /// Every variable.
    pub const ALL: [Self; 15] = [
        Self::AlbumArtist,
        Self::AlbumTitle,
        Self::DiscNumber,
        Self::DiscTotal,
        Self::IsMultiDisc,
        Self::OriginalReleaseDate,
        Self::OriginalReleaseDay,
        Self::OriginalReleaseMonth,
        Self::OriginalReleaseYear,
        Self::ParentalAdvisory,
        Self::ReleaseDate,
        Self::ReleaseYear,
        Self::TrackArtist,
        Self::TrackPosition,
        Self::TrackTitle,
    ];

    fn value(self, tags: &Tags) -> Option<String> {
        let text = |key| tags.first(key).map(str::to_owned);
        let number = |key| tags.number(key).map(|number| format!("{number:02}"));
        let date = |key, part: usize| {
            let (year, month, day) = split_date(tags.first(key)?);
            [Some(year), month, day][part].map(str::to_owned)
        };
        match self {
            Self::AlbumArtist => text(Key::AlbumArtist),
            Self::AlbumTitle => text(Key::Album),
            Self::DiscNumber => number(Key::DiscNumber),
            Self::DiscTotal => tags.disc_total().map(|total| format!("{total:02}")),
            Self::IsMultiDisc => (tags.disc_total()? > 1).then(String::new),
            Self::OriginalReleaseDate => text(Key::OriginalDate),
            Self::OriginalReleaseYear => date(Key::OriginalDate, 0),
            Self::OriginalReleaseMonth => date(Key::OriginalDate, 1),
            Self::OriginalReleaseDay => date(Key::OriginalDate, 2),
            Self::ParentalAdvisory => match tags.first(Key::Advisory)? {
                "1" => Some("Explicit".to_owned()),
                "2" => Some("Clean".to_owned()),
                _ => None,
            },
            Self::ReleaseDate => text(Key::Date),
            Self::ReleaseYear => date(Key::Date, 0),
            Self::TrackArtist => text(Key::Artist),
            Self::TrackPosition => number(Key::TrackNumber),
            Self::TrackTitle => text(Key::Title),
        }
    }
}

/// The name that templates use.
impl fmt::Display for Variable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// Splits dates like `1997`, `1997-09-22` or `19970922`.
fn split_date(date: &str) -> (&str, Option<&str>, Option<&str>) {
    if date.contains('-') {
        let mut parts = date.splitn(3, '-');
        let year = parts.next().unwrap_or_default();
        return (
            year,
            parts.next(),
            parts.next().and_then(|day| day.get(..2)),
        );
    }
    match date.get(..4) {
        Some(year) => (year, date.get(4..6), date.get(6..8)),
        None => (date, None, None),
    }
}

/// Why a template is invalid.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TemplateError {
    /// There's no such [`Variable`].
    #[error("there's no variable ${0}")]
    UnknownVariable(String),
    /// A `{` has no `}`.
    #[error("a {{ is never closed")]
    Unclosed,
    /// All songs would get the same name.
    #[error("the file name needs $TrackTitle or $TrackPosition")]
    SameForAll,
}

impl FromStr for Template {
    type Err = TemplateError;

    fn from_str(text: &str) -> Result<Self, TemplateError> {
        let mut rest = text;
        let parts = parse(&mut rest, false)?;
        fn tells_songs_apart(parts: &[Part]) -> bool {
            parts.iter().any(|part| match part {
                Part::Text(_) => false,
                Part::Variable(variable) => {
                    matches!(variable, Variable::TrackTitle | Variable::TrackPosition)
                }
                Part::Optional(parts) => tells_songs_apart(parts),
            })
        }
        if !tells_songs_apart(&parts) {
            return Err(TemplateError::SameForAll);
        }
        Ok(Self { parts })
    }
}

/// Reads until the end, or until the `}` if this is in a block.
fn parse(rest: &mut &str, is_in_block: bool) -> Result<Vec<Part>, TemplateError> {
    let mut parts = Vec::new();
    let mut text = String::new();
    while let Some(c) = rest.chars().next() {
        *rest = &rest[c.len_utf8()..];
        let part = match c {
            '\\' => {
                let next = rest.chars().next();
                *rest = &rest[next.map_or(0, char::len_utf8)..];
                text.push(next.unwrap_or('\\'));
                continue;
            }
            '$' => match variable(rest)? {
                Some(variable) => Part::Variable(variable),
                None => {
                    text.push('$');
                    continue;
                }
            },
            '{' if !is_in_block => Part::Optional(parse(rest, true)?),
            '}' if is_in_block => {
                parts.push(Part::Text(text));
                return Ok(parts);
            }
            c => {
                text.push(c);
                continue;
            }
        };
        parts.push(Part::Text(std::mem::take(&mut text)));
        parts.push(part);
    }
    if is_in_block {
        return Err(TemplateError::Unclosed);
    }
    parts.push(Part::Text(text));
    Ok(parts)
}

/// Reads what follows a `$`. It's only a dollar if there's no name.
fn variable(rest: &mut &str) -> Result<Option<Variable>, TemplateError> {
    let length = |text: &str| {
        text.bytes()
            .take_while(|&b| b.is_ascii_alphanumeric() || b == b'_')
            .count()
    };
    let (name, end) = match rest.strip_prefix('(') {
        Some(inner) => match length(inner) {
            end if inner[end..].starts_with(')') => (&inner[..end], end + 2),
            _ => return Ok(None),
        },
        None => (&rest[..length(rest)], length(rest)),
    };
    if name.is_empty() {
        return Ok(None);
    }
    *rest = &rest[end..];
    let mut all = Variable::ALL.into_iter();
    all.find(|variable| variable.to_string() == name)
        .map(Some)
        .ok_or_else(|| TemplateError::UnknownVariable(name.to_owned()))
}

/// How to name songs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Naming {
    template: Template,
    /// The longest first.
    replacements: Vec<(String, String)>,
}

impl Default for Naming {
    fn default() -> Self {
        let template = DEFAULT_TEMPLATE.parse().expect("there's a test for it");
        Self::new(template, DEFAULT_REPLACEMENTS.iter().copied())
    }
}

/// The name of a song.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    /// Where the song belongs in the library, without the extension.
    pub path: PathBuf,
    /// Whether something was too long for the file system and got cut off.
    pub is_shortened: bool,
}

/// A song can't be named, because a tag is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the name needs ${0}, but the tags don't have it")]
pub struct MissingVariable(pub Variable);

impl Naming {
    /// Names songs with `template`, and then replaces each first text by the second.
    /// If several fit, the longest counts. Nothing is replaced twice.
    #[must_use]
    pub fn new<'a>(
        template: Template,
        replacements: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Self {
        let mut replacements: Vec<_> = replacements
            .into_iter()
            .filter(|(from, _)| !from.is_empty())
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
            .collect();
        replacements.sort_by_cached_key(|(from, _)| (std::cmp::Reverse(from.len()), from.clone()));
        Self {
            template,
            replacements,
        }
    }

    /// Where a song with these tags belongs.
    ///
    /// # Errors
    ///
    /// If the template needs a tag that isn't there.
    pub fn name(&self, tags: &Tags) -> Result<Name, MissingVariable> {
        let mut text = String::new();
        render(&self.template.parts, tags, &mut text)?;
        let mut name = Name {
            path: PathBuf::new(),
            is_shortened: false,
        };
        for part in text.split('/') {
            let part = printable(&self.replace(part));
            let part = part.trim();
            let short = shorten(part);
            name.is_shortened |= short.len() < part.len();
            match short {
                "" => {}
                // These mean this folder and the one above.
                "." => name.path.push("\u{2024}"),
                ".." => name.path.push("\u{2025}"),
                short => name.path.push(short),
            }
        }
        Ok(name)
    }

    fn replace(&self, text: &str) -> String {
        let mut replaced = String::new();
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let mut replacements = self.replacements.iter();
            match replacements.find(|(from, _)| rest.starts_with(from)) {
                Some((from, to)) => {
                    replaced += &to.replace('/', SLASH);
                    rest = &rest[from.len()..];
                }
                None => {
                    replaced.push(c);
                    rest = &rest[c.len_utf8()..];
                }
            }
        }
        replaced
    }
}

fn render(parts: &[Part], tags: &Tags, text: &mut String) -> Result<(), MissingVariable> {
    for part in parts {
        match part {
            Part::Text(literal) => *text += literal,
            Part::Variable(variable) => {
                let value = variable.value(tags).ok_or(MissingVariable(*variable))?;
                *text += &value.replace('/', SLASH);
            }
            Part::Optional(parts) => {
                let mut optional = String::new();
                if render(parts, tags, &mut optional).is_ok() {
                    *text += &optional;
                }
            }
        }
    }
    Ok(())
}

fn shorten(name: &str) -> &str {
    name[..name.floor_char_boundary(LONGEST)].trim_end()
}

/// Groups of paths that are the same on phones, where case doesn't matter. Each is a
/// position in `paths`. Only groups of two or more are listed.
#[must_use]
pub fn collisions<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<Vec<usize>> {
    let mut groups: HashMap<Vec<u8>, Vec<usize>> = HashMap::new();
    for (position, path) in paths.into_iter().enumerate() {
        groups.entry(comparable(path)).or_default().push(position);
    }
    let mut groups: Vec<_> = groups
        .into_values()
        .filter(|group| group.len() > 1)
        .collect();
    groups.sort_unstable();
    groups
}

/// Two paths that Android's shared storage can't tell apart give the same result.
#[must_use]
pub fn comparable(path: &Path) -> Vec<u8> {
    match path.to_str() {
        Some(path) => path
            .nfd()
            .flat_map(char::to_lowercase)
            .nfd()
            .collect::<String>()
            .into_bytes(),
        None => path.as_os_str().as_encoded_bytes().to_owned(),
    }
}

/// The folder for the cover of an album with these songs. Discs share one, so it's
/// not in the folder of a disc.
#[must_use]
pub fn album_folder<'a>(songs: impl IntoIterator<Item = &'a Path>) -> PathBuf {
    let mut folders = songs
        .into_iter()
        .map(|song| song.parent().unwrap_or(Path::new("")));
    let first = folders.next().unwrap_or(Path::new(""));
    let mut folder = folders.fold(first, |common, folder| {
        common
            .ancestors()
            .find(|ancestor| folder.starts_with(ancestor))
            .unwrap_or(Path::new(""))
    });
    if let (Some(name), Some(parent)) = (folder.file_name(), folder.parent())
        && name.to_str().is_some_and(is_disc_folder)
        && parent != Path::new("")
    {
        folder = parent;
    }
    folder.to_owned()
}
