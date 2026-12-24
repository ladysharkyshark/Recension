//! When two pieces of text count as the same.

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

    proptest! {
        #[test]
        fn folding_twice_changes_nothing(text in "\\PC*") {
            let once = fold(&text);
            prop_assert_eq!(fold(&once), once);
        }
    }
}
