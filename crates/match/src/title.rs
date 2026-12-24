//! How similar two titles or names are.

use recension_core::text::fold;

/// A title, prepared for comparing it often.
#[derive(Clone, Debug)]
pub(crate) struct Title {
    words: String,
    /// Without endings like `(2015 Remaster)`.
    plain: String,
}

/// Endings with these words only say which edition it is.
const EDITION: [&str; 11] = [
    "remaster",
    "remastered",
    "deluxe",
    "expanded",
    "edition",
    "anniversary",
    "explicit",
    "bonus",
    "feat",
    "ft",
    "featuring",
];

/// Unless one of these is there too. Then it's a different recording.
const RECORDING: [&str; 7] = [
    "live",
    "remix",
    "mix",
    "demo",
    "instrumental",
    "acoustic",
    "karaoke",
];

impl Title {
    pub(crate) fn new(title: &str) -> Self {
        let folded = fold(title);
        Self {
            words: words(&folded),
            plain: words(without_edition(&folded)),
        }
    }

    /// 1 if they are the same, and 0 if they have nothing in common.
    pub(crate) fn similarity(&self, other: &Self) -> f64 {
        if self.words == other.words {
            return 1.0;
        }
        // Not quite the same, so that a better match wins.
        let plain = 0.98 * strsim::normalized_levenshtein(&self.plain, &other.plain);
        plain.max(strsim::normalized_levenshtein(&self.words, &other.words))
    }
}

/// The words, with one space between them.
fn words(folded: &str) -> String {
    let words: Vec<_> = folded
        .replace('&', " and ")
        .replace('\'', "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect();
    if words.is_empty() {
        // Some titles are only punctuation.
        folded.trim().to_owned()
    } else {
        words.join(" ")
    }
}

fn without_edition(mut title: &str) -> &str {
    loop {
        title = title.trim_end();
        let start = if title.ends_with(')') {
            title.rfind('(')
        } else if title.ends_with(']') {
            title.rfind('[')
        } else if let Some(start) = title.rfind(" - ") {
            Some(start)
        } else {
            title.rfind(" feat. ").or_else(|| title.rfind(" ft. "))
        };
        match start {
            // Something has to be left.
            Some(start) if start > 0 && names_edition(&title[start..]) => title = &title[..start],
            _ => return title,
        }
    }
}

fn names_edition(ending: &str) -> bool {
    let words = words(ending);
    let has = |list: &[&str]| words.split(' ').any(|word| list.contains(&word));
    matches!(&*words, "album version" | "single" | "ep") || (has(&EDITION) && !has(&RECORDING))
}

/// The title without endings that only say which edition it is, like
/// `(2015 Remaster)` or ` - Single`.
#[must_use]
pub fn plain(title: &str) -> &str {
    // Folding moves things around, so this can't use the folded text. All
    // brackets and words that matter are ASCII, where lowercase is as long.
    let lower = title.to_ascii_lowercase();
    &title[..without_edition(&lower).len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn similarity(a: &str, b: &str) -> f64 {
        Title::new(a).similarity(&Title::new(b))
    }

    #[test]
    fn spelling_doesnt_matter() {
        assert_eq!(similarity("Rock’n Roll", "Rock'n roll"), 1.0);
        assert_eq!(
            similarity("Beats, Rhymes & Life", "Beats Rhymes and Life"),
            1.0
        );
        assert_eq!(similarity("???", "???"), 1.0);
        assert!(similarity("???", "!!!") < 0.5);
    }

    #[test]
    fn endings_that_name_the_edition_hardly_matter() {
        for (a, b) in [
            ("Dreams (2001 Remaster)", "Dreams"),
            ("Dreams - 2001 Remaster", "Dreams"),
            ("One of These Days (Album Version)", "One of These Days"),
            ("Tusk  (2015 Remaster)", "Tusk"),
            ("Lithium [Explicit] (Remastered 2021)", "Lithium"),
            ("Sofia - Single", "Sofia"),
            ("Stan (feat. Dido)", "Stan"),
            ("Stan feat. Dido", "Stan"),
        ] {
            assert!(similarity(a, b) > 0.97, "{a} and {b}");
        }
    }

    #[test]
    fn endings_that_name_another_recording_matter() {
        for ending in ["(live)", "(Demo)", "(Remastered Live)", "(Dave remix)"] {
            assert!(similarity(&format!("Alison {ending}"), "Alison") < 0.8);
        }
        assert_eq!(plain("(Remastered)"), "(Remastered)");
    }

    #[test]
    fn shortens_the_original_text() {
        assert_eq!(plain("Tusk  (2015 Remaster)"), "Tusk");
        assert_eq!(plain("Ágætis byrjun (Deluxe)"), "Ágætis byrjun");
        assert_eq!(plain("Homogenic"), "Homogenic");
    }

    proptest! {
        #[test]
        fn similarity_is_symmetric_and_in_range(a in "\\PC{0,12}", b in "\\PC{0,12}") {
            let value = similarity(&a, &b);
            prop_assert!((0.0..=1.0).contains(&value));
            prop_assert_eq!(value, similarity(&b, &a));
            prop_assert_eq!(similarity(&a, &a), 1.0);
            prop_assert!(a.starts_with(plain(&a)));
        }
    }
}
