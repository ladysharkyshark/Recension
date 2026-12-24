//! What we can tell about a file without reading it.

use std::path::Path;

/// What a file is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileKind {
    /// Music. Whether we can read it only turns out later.
    Audio,
    /// Lyrics with timestamps, in an `.lrc` file.
    SyncedLyrics,
    /// Text, which is lyrics if it has the same name as a track.
    Text,
    /// A picture.
    Image,
    /// Anything else, including hidden files.
    Other,
}

impl FileKind {
    /// Looks at the extension of `path`.
    #[must_use]
    pub fn of(path: &Path) -> Self {
        // macOS leaves files like `._song.flac` behind, which aren't audio.
        let hidden = path
            .file_name()
            .is_none_or(|name| name.as_encoded_bytes().starts_with(b"."));
        let Some(extension) = path.extension().and_then(|e| e.to_str()) else {
            return Self::Other;
        };
        if hidden {
            return Self::Other;
        }

        match extension.to_ascii_lowercase().as_str() {
            // `tags` can't read the last three. They are here so that they show up
            // as unreadable, rather than not at all.
            "flac" | "m4a" | "m4b" | "mp3" | "aac" | "opus" | "ogg" | "oga" | "spx" | "wav"
            | "aif" | "aiff" | "aifc" | "wv" | "ape" | "mpc" | "dsf" | "dff" | "wma" | "tta"
            | "tak" => Self::Audio,
            "lrc" => Self::SyncedLyrics,
            "txt" => Self::Text,
            "jpg" | "jpeg" | "png" | "webp" | "avif" | "jxl" | "gif" | "bmp" | "tif" | "tiff" => {
                Self::Image
            }
            _ => Self::Other,
        }
    }
}

/// What tells us that a file has changed, without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stamp {
    /// In bytes.
    pub size: u64,
    /// When the content last changed, in nanoseconds since 1970. Programs can
    /// set this to anything.
    pub modified: i64,
    /// When anything about the file last changed. Programs can't fake this one.
    pub changed: i64,
}

impl Stamp {
    /// Differs from every real file, so the next scan will read it again.
    pub const UNKNOWN: Self = Self {
        size: 0,
        modified: 0,
        changed: 0,
    };
}

/// Whether `path` is an image that players will use as an album's cover.
#[must_use]
pub fn is_cover(path: &Path) -> bool {
    FileKind::of(path) == FileKind::Image
        && path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| {
                ["cover", "folder", "front"]
                    .iter()
                    .any(|name| stem.eq_ignore_ascii_case(name))
            })
}

/// Whether a folder holds one disc of an album, like `Disc 2` or `CD1 - Live`.
#[must_use]
pub fn is_disc_folder(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let Some(rest) = ["disc", "disk", "cd"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
    else {
        return false;
    };
    let rest = rest.trim_start_matches([' ', '_', '-', '.', '#']);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    // Three digits or more is probably a title, like `CD 1994`.
    (1..=2).contains(&digits) && !rest[digits..].starts_with(char::is_alphanumeric)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_files_by_extension() {
        let kind = |path: &str| FileKind::of(Path::new(path));
        assert_eq!(kind("a/01.FLAC"), FileKind::Audio);
        assert_eq!(kind("a/01.lrc"), FileKind::SyncedLyrics);
        assert_eq!(kind("a/01.txt"), FileKind::Text);
        assert_eq!(kind("a/cover.jpg"), FileKind::Image);
        assert_eq!(kind("a/rip.log"), FileKind::Other);
        assert_eq!(kind("a/flac"), FileKind::Other);
        assert_eq!(kind("a/._01.flac"), FileKind::Other);
    }

    #[test]
    fn knows_covers() {
        assert!(is_cover(Path::new("a/Cover.jpg")));
        assert!(is_cover(Path::new("a/folder.PNG")));
        assert!(!is_cover(Path::new("a/back.jpg")));
        assert!(!is_cover(Path::new("a/cover.txt")));
    }

    #[test]
    fn knows_disc_folders() {
        for name in [
            "Disc 2",
            "CD1",
            "cd 02",
            "Disk_3",
            "Disc 1 - Live",
            "CD 2: B",
        ] {
            assert!(is_disc_folder(name), "{name}");
        }
        for name in ["Discovery", "CD", "CD 1994", "Disc One", "2", "Disc 2nd"] {
            assert!(!is_disc_folder(name), "{name}");
        }
    }
}
