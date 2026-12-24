//! Compares text, and prepares it for showing.

use std::time::Duration;

use unicode_normalization::UnicodeNormalization;

/// Rewrites `text` so that spellings people consider equal become equal.
///
/// Case, accents and typographic punctuation are ignored. MusicBrainz writes
/// `Don’t` with a curly apostrophe, and nobody types that into a search box.
///
/// ```
/// use recension_core::text::fold;
///
/// assert_eq!(fold("Björk"), fold("BJORK"));
/// assert_eq!(fold("Don’t"), fold("don't"));
/// assert_ne!(fold("か"), fold("が"));
/// ```
#[must_use]
pub fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for c in text.nfkd().flat_map(char::to_lowercase) {
        match c {
            // Accents, which `nfkd` has split from their letters. The marks that
            // turn か into が are elsewhere in Unicode, and stay.
            '\u{300}'..='\u{36f}' => {}
            '‘' | '’' | '‚' | '‛' | 'ʼ' | '′' => folded.push('\''),
            '“' | '”' | '„' | '‟' | '″' => folded.push('"'),
            '‐'..='―' | '−' => folded.push('-'),
            // Letters that Unicode doesn't consider accented.
            'ß' => folded.push_str("ss"),
            'æ' => folded.push_str("ae"),
            'œ' => folded.push_str("oe"),
            'ø' => folded.push('o'),
            'đ' | 'ð' => folded.push('d'),
            'ł' => folded.push('l'),
            'ı' => folded.push('i'),
            'þ' => folded.push_str("th"),
            'ς' => folded.push('σ'),
            c => folded.push(c),
        }
    }
    folded.nfc().collect()
}

/// Replaces control characters. A tag could otherwise do anything to a terminal
/// that a program can do, or take up several lines in a list.
#[must_use]
pub fn printable(text: &str) -> String {
    text.replace(char::is_control, "\u{fffd}")
}

/// Writes a duration like `3:05` or `1:00:10`.
#[must_use]
pub fn duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Like `1.2 GB`.
#[must_use]
pub fn size(bytes: u64) -> String {
    let megabytes = bytes.div_ceil(1_000_000);
    if megabytes < 1000 {
        format!("{megabytes} MB")
    } else {
        format!("{:.1} GB", megabytes as f64 / 1000.0)
    }
}

/// Writes a number and what it counts, like `1 track` or `3 tracks`.
#[must_use]
pub fn count(number: usize, thing: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {thing}{plural}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn ignores_case_and_accents() {
        assert_eq!(fold("Sigur Rós"), "sigur ros");
        assert_eq!(fold("MØ"), "mo");
        assert_eq!(fold("STRASSE"), fold("Straße"));
        assert_eq!(fold("İstanbul"), "istanbul");
        assert_eq!(fold("ΟΔΟΣ"), fold("οδος"));
    }

    #[test]
    fn ignores_typographic_punctuation() {
        assert_eq!(fold("“Heroes”"), "\"heroes\"");
        assert_eq!(fold("Jay‐Z"), "jay-z");
        assert_eq!(fold("Wait…"), "wait...");
    }

    #[test]
    fn keeps_what_distinguishes_words_in_other_scripts() {
        assert_ne!(fold("はな"), fold("ばな"));
        assert_eq!(fold("ｶﾞ"), "ガ");
        assert_eq!(fold("한국"), "한국");
    }

    #[test]
    fn durations_are_short() {
        let text = |seconds| duration(Duration::from_secs(seconds));
        assert_eq!(
            [text(9), text(605), text(3661)],
            ["0:09", "10:05", "1:01:01"]
        );
    }

    #[test]
    fn printable_text_stays_on_its_line() {
        assert_eq!(printable("a\r\n\x1b[2Jb"), "a\u{fffd}\u{fffd}\u{fffd}[2Jb");
        assert_eq!(printable("Björk か"), "Björk か");
    }

    proptest! {
        #[test]
        fn folding_twice_changes_nothing(text in "\\PC*") {
            let once = fold(&text);
            prop_assert_eq!(fold(&once), once);
        }
    }
}
