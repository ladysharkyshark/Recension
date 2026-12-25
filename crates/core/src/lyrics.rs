//! Which lyrics a song gets, if there are several or none.
//!
//! Lyrics with timestamps always win over those without. If a song's own lyrics
//! disagree or have no timestamps, it's worth looking online.

use std::time::Duration;

/// How much longer than the song its lyrics may be. Players and databases don't agree
/// on the exact length.
const TOLERANCE: Duration = Duration::from_secs(5);

/// What to do about a song's lyrics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Use these.
    Use(String),
    /// Look for some with timestamps. Without success, do that.
    LookUp(Otherwise),
}

/// What to do if there's nothing online.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Otherwise {
    /// There are no lyrics.
    Nothing,
    /// Use these, even without timestamps.
    Use(String),
    /// Let someone choose between these.
    Ask(Vec<String>),
}

/// Decides about the lyrics from a song's tags and from the files next to it. Texts
/// that say the same count as one.
///
/// ```
/// use recension_core::lyrics::{Decision, decide};
///
/// let decision = decide(["Alison, I'm lost", "[00:23.10]Alison, I'm lost"]);
/// assert_eq!(decision, Decision::Use("[00:23.10]Alison, I'm lost".into()));
/// ```
#[must_use]
pub fn decide<'a>(lyrics: impl IntoIterator<Item = &'a str>) -> Decision {
    let (mut synced, mut plain) = (Versions::default(), Versions::default());
    for text in lyrics {
        if has_timestamps(text) {
            synced.add(text);
        } else if !text.trim().is_empty() {
            plain.add(text);
        }
    }
    let is_synced = !synced.0.is_empty();
    let versions = if is_synced { synced } else { plain };
    let mut texts = versions.0.into_iter().map(|(_, text)| text.to_owned());
    match (texts.next(), texts.next()) {
        (None, _) => Decision::LookUp(Otherwise::Nothing),
        (Some(text), None) if is_synced => Decision::Use(text),
        (Some(text), None) => Decision::LookUp(Otherwise::Use(text)),
        (Some(one), Some(other)) => {
            let all = [one, other].into_iter().chain(texts).collect();
            Decision::LookUp(Otherwise::Ask(all))
        }
    }
}

/// Different lyrics, with what makes them different.
#[derive(Default)]
struct Versions<'a>(Vec<(Vec<Line>, &'a str)>);

/// When a line starts, in milliseconds, and its text.
type Line = (Option<u64>, String);

impl<'a> Versions<'a> {
    fn add(&mut self, text: &'a str) {
        let lines = lines(text);
        match self.0.iter_mut().find(|(known, _)| *known == lines) {
            // The longer one has more to it, like the time of every word.
            Some((_, known)) if known.len() < text.len() => *known = text,
            Some(_) => {}
            None => self.0.push((lines, text)),
        }
    }
}

/// The lines in the order they're sung, without anything that doesn't matter: empty
/// lines, details like `[ar:Björk]`, spaces, and times of single words.
fn lines(text: &str) -> Vec<Line> {
    let is_synced = has_timestamps(text);
    let mut lines = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let (times, words) = split(line);
        let words = without_word_times(words);
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        if words.is_empty() || is_synced && times.is_empty() {
            continue;
        }
        if times.is_empty() {
            lines.push((None, words));
        } else {
            // A chorus can have the times of all its repetitions.
            lines.extend(times.into_iter().map(|time| (Some(time), words.clone())));
        }
    }
    lines.sort_by_key(|&(time, _)| time);
    lines
}

/// Splits a line into the times at its start and the rest.
fn split(line: &str) -> (Vec<u64>, &str) {
    let mut times = Vec::new();
    let mut rest = line.trim_start();
    while let Some((time, after)) = rest
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .and_then(|(time, after)| Some((milliseconds(time)?, after)))
    {
        times.push(time);
        rest = after.trim_start();
    }
    (times, rest)
}

/// Reads times like `1:02`, `01:02.34`, `01:02.345` and `01:02:34`.
fn milliseconds(time: &str) -> Option<u64> {
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let (minutes, rest) = time.split_once(':')?;
    let (seconds, fraction) = rest.split_once(['.', ':']).unwrap_or((rest, "0"));
    if ![minutes, seconds, fraction].into_iter().all(is_number) {
        return None;
    }
    let fraction: u64 = format!("{fraction:0<3}")[..3].parse().ok()?;
    let minutes: u64 = minutes.parse().ok()?;
    let seconds: u64 = seconds.parse().ok()?;
    let seconds = minutes.checked_mul(60)?.checked_add(seconds)?;
    seconds.checked_mul(1000)?.checked_add(fraction)
}

/// Removes times like `<00:12.34>`, which some files have for every word.
fn without_word_times(line: &str) -> String {
    let mut words = String::with_capacity(line.len());
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('<') {
        words.push_str(before);
        match after.split_once('>') {
            Some((time, after)) if milliseconds(time).is_some() => rest = after,
            _ => {
                words.push('<');
                rest = after;
            }
        }
    }
    words.push_str(rest);
    words
}

/// Whether any line starts like `[01:23]`. Lines like `[ar:Björk]` don't count.
#[must_use]
pub fn has_timestamps(lyrics: &str) -> bool {
    let lyrics = lyrics.trim_start_matches('\u{feff}');
    lyrics.lines().any(|line| !split(line).0.is_empty())
}

/// Whether these can be the lyrics of a song with this length: they have timestamps
/// and words, and end before the song does.
#[must_use]
pub fn fits(lyrics: &str, length: Duration) -> bool {
    let lines = lines(lyrics);
    let last = lines.last().and_then(|&(time, _)| time);
    last.is_some_and(|last| Duration::from_millis(last) <= length + TOLERANCE)
}

/// Reads a file with lyrics. Nothing if its encoding isn't clear, because guessing
/// would garble some of them.
#[must_use]
pub fn read(content: &[u8]) -> Option<String> {
    let wide = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let (units, rest) = rest.as_chunks::<2>();
        let units: Vec<_> = units.iter().map(|&bytes| unit(bytes)).collect();
        rest.is_empty().then(|| String::from_utf16(&units).ok())?
    };
    match content {
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8(rest.to_vec()).ok(),
        _ => String::from_utf8(content.to_vec()).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYNCED: &str = "[ar:Slowdive]\n[00:23.10]Alison\n[00:25.00]I'm lost";

    fn ask(texts: &[&str]) -> Decision {
        let texts = texts.iter().map(|&text| text.to_owned()).collect();
        Decision::LookUp(Otherwise::Ask(texts))
    }

    #[test]
    fn recognizes_timestamps() {
        assert!(has_timestamps("[ar:Björk]\n[00:12.34]Hello"));
        assert!(has_timestamps("  [1:02] Hello"));
        assert!(has_timestamps("\u{feff}[01:02:34]Hello"));
        assert!(!has_timestamps("[ar:Björk]\nHello"));
        assert!(!has_timestamps("[Chorus]\nHello"));
        assert!(!has_timestamps("Meet me at 10:30"));
        assert!(!has_timestamps("[99999999999999999999:00]Hello"));
        assert!(!has_timestamps("[00:00.é]Hello"));
    }

    #[test]
    fn uses_the_only_synced_ones() {
        assert_eq!(decide([SYNCED]), Decision::Use(SYNCED.into()));
        let decision = decide(["Alison\nsomething else", SYNCED, ""]);
        assert_eq!(decision, Decision::Use(SYNCED.into()));
    }

    #[test]
    fn looks_for_better_ones() {
        assert_eq!(decide([]), Decision::LookUp(Otherwise::Nothing));
        assert_eq!(decide([" \n"]), Decision::LookUp(Otherwise::Nothing));
        let plain = "Alison\n\nI'm lost";
        let decision = decide([plain, "Alison \r\nI'm lost\r\n"]);
        let longer = "Alison \r\nI'm lost\r\n";
        assert_eq!(decision, Decision::LookUp(Otherwise::Use(longer.into())));
        assert_eq!(decide([plain, "Machine gun"]), ask(&[plain, "Machine gun"]));
    }

    #[test]
    fn sees_through_different_spellings() {
        for same in [
            "\u{feff}[00:23.100] Alison\r\n\r\n[00:25.00]  I'm   lost\r\n",
            "[00:25]I'm lost\n[00:23.1]Alison",
            "[by:someone]\n[0:23:10]Alison\n[00:24.00]\n[00:25.00]I'm lost",
            "[00:23.10]<00:23.10>Alison\n[00:25.00]<00:25.00>I'm <00:25.50>lost",
        ] {
            let longer = if same.len() > SYNCED.len() {
                same
            } else {
                SYNCED
            };
            assert_eq!(decide([SYNCED, same]), Decision::Use(longer.into()));
        }
        let repeated = "[00:01.00][00:03.00]La\n[00:02.00]Lo";
        let written_out = "[00:01.00]La\n[00:02.00]Lo\n[00:03.00]La";
        assert_eq!(
            decide([repeated, written_out]),
            Decision::Use(written_out.into())
        );
    }

    #[test]
    fn asks_about_different_ones() {
        for other in [
            "[00:23.50]Alison\n[00:25.00]I'm lost",
            "[00:23.10]Alison\n[00:25.00]I'm found",
            "[00:23.10]Alison",
            "[00:23.10]Alison <3\n[00:25.00]I'm lost",
        ] {
            assert_eq!(decide([SYNCED, other, SYNCED]), ask(&[SYNCED, other]));
        }
    }

    #[test]
    fn compares_lyrics_with_the_length_of_the_song() {
        let seconds = Duration::from_secs;
        assert!(fits(SYNCED, seconds(200)));
        assert!(fits(SYNCED, seconds(22)));
        assert!(!fits(SYNCED, seconds(15)));
        assert!(!fits("Alison", seconds(200)));
        assert!(!fits("[00:01.00]", seconds(200)));
    }

    #[test]
    fn reads_only_clear_encodings() {
        let text = Some("Jóga".to_owned());
        assert_eq!(read("Jóga".as_bytes()), text);
        assert_eq!(read("\u{feff}Jóga".as_bytes()), text);
        assert_eq!(read(b"\xff\xfeJ\0\xf3\0g\0a\0"), text);
        assert_eq!(read(b"\xfe\xff\0J\0\xf3\0g\0a"), text);
        assert_eq!(read(b"\xff\xfeJ\0\xf3"), None);
        assert_eq!(read(b"J\xf3ga"), None);
    }
}
