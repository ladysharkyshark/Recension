//! Picks the release that fits best.

use std::cmp::Reverse;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::compare::{Agreement, Comparison};
use crate::files::Files;
use crate::release::Release;

/// Below this [fit](Comparison::fit), it's a different album.
const RELATED: f64 = 0.6;

/// Below this one, someone should have a look.
const GOOD: f64 = 0.85;

/// A release whose fit is this much worse than the best can't win by having the
/// right label or barcode.
const SAME_ALBUM: f64 = 0.1;

/// Editions that are this close are equally good.
const CLOSE: f64 = 0.25;

/// What to prefer when several editions fit equally well.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preferences {
    /// Two-letter codes of the countries to prefer. `XW` is the whole world.
    pub countries: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            countries: vec!["US".to_owned(), "XW".to_owned()],
        }
    }
}

/// How an album's files compare with several releases.
#[derive(Clone, Debug, PartialEq)]
pub struct Matches {
    /// The releases, the best first. The first one is the pick, unless the
    /// verdict is [`NoMatch`](Verdict::NoMatch).
    pub candidates: Vec<Candidate>,
    /// How sure we are.
    pub verdict: Verdict,
}

/// A release and how it compares.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// The release.
    pub release: Release,
    /// The comparison with the files.
    pub comparison: Comparison,
}

/// How sure we are about a pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    /// One release clearly fits best.
    Picked,
    /// The pick may be wrong.
    Check(Doubt),
    /// Tracks are missing or extra, so nothing should happen without asking.
    Confirm,
    /// Nothing fits.
    NoMatch,
    /// The files already have this release's ID.
    Kept(Option<IdDoubt>),
}

/// Why someone should have a look at a pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Doubt {
    /// This many editions fit equally well, including the pick.
    Close(usize),
    /// It fits best, but not well.
    PoorFit,
}

/// Why the ID in the files may be wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdDoubt {
    /// The release has other tracks than the files.
    Tracks,
    /// The candidate at this position fits clearly better.
    Better(usize),
}

impl Verdict {
    /// One word for it, for scripts.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Picked => "picked",
            Self::Check(_) => "check",
            Self::Confirm => "confirm",
            Self::NoMatch => "none",
            Self::Kept(_) => "kept",
        }
    }

    /// Whether someone should have a look.
    #[must_use]
    pub const fn needs_attention(self) -> bool {
        !matches!(self, Self::Picked | Self::Kept(None))
    }
}

/// Like `check this: 3 editions fit equally well`.
impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Picked => f.write_str("clearly the best"),
            Self::Check(Doubt::Close(editions)) => {
                write!(f, "check this: {editions} editions fit equally well")
            }
            Self::Check(Doubt::PoorFit) => f.write_str("check this: it doesn't fit well"),
            Self::Confirm => f.write_str("please confirm: tracks are missing or extra"),
            Self::NoMatch => f.write_str("nothing found"),
            Self::Kept(None) => f.write_str("kept"),
            Self::Kept(Some(IdDoubt::Tracks)) => {
                f.write_str("kept, but its tracks don't fit the files")
            }
            Self::Kept(Some(IdDoubt::Better(_))) => {
                f.write_str("kept, but another edition fits better")
            }
        }
    }
}

/// Compares `files` with all `releases`, and picks one.
///
/// If the files have the ID of one of them, that one stays.
#[must_use]
pub fn pick(files: &Files, releases: Vec<Release>, preferences: &Preferences) -> Matches {
    let mut candidates: Vec<_> = releases
        .into_iter()
        .map(|release| {
            let comparison = Comparison::new(files, &release);
            let score = (comparison.fit(), comparison.edition());
            (
                score,
                Candidate {
                    release,
                    comparison,
                },
            )
        })
        .collect();
    // The ID makes the order independent of the order they came in.
    candidates.sort_by(|(_, a), (_, b)| a.release.id.cmp(&b.release.id));
    candidates.dedup_by(|(_, a), (_, b)| a.release.id == b.release.id);

    let best_fit = candidates
        .iter()
        .map(|((fit, _), _)| *fit)
        .fold(0.0, f64::max);
    let is_same_album = |fit: f64| fit >= best_fit - SAME_ALBUM;
    let best_edition = candidates
        .iter()
        .filter(|((fit, _), _)| is_same_album(*fit))
        .map(|((_, edition), _)| *edition)
        .fold(f64::MIN, f64::max);
    let is_close =
        |(fit, edition): (f64, f64)| is_same_album(fit) && edition >= best_edition - CLOSE;

    candidates.sort_by(|(a, first), (b, second)| {
        let close = is_close(*a);
        is_close(*b).cmp(&close).then_with(|| {
            if close {
                preference(&first.release, preferences)
                    .cmp(&preference(&second.release, preferences))
            } else {
                is_same_album(b.0)
                    .cmp(&is_same_album(a.0))
                    .then(b.1.total_cmp(&a.1))
            }
        })
    });
    let close = candidates
        .iter()
        .filter(|(score, _)| is_close(*score))
        .count();
    let mut candidates: Vec<_> = candidates
        .into_iter()
        .map(|(_, candidate)| candidate)
        .collect();

    let kept = files.release.as_deref().and_then(|id| {
        let has_id = |candidate: &Candidate| candidate.release.id == id;
        candidates.iter().position(has_id)
    });
    if let Some(position) = kept {
        let current = candidates.remove(position);
        candidates.insert(0, current);
        return Matches {
            verdict: Verdict::Kept(doubt_id(&candidates)),
            candidates,
        };
    }

    let verdict = match candidates.first() {
        Some(best) if best_fit >= RELATED => {
            if !best.comparison.is_complete() {
                Verdict::Confirm
            } else if best.comparison.fit() < GOOD {
                Verdict::Check(Doubt::PoorFit)
            } else if close > 1 {
                Verdict::Check(Doubt::Close(close))
            } else {
                Verdict::Picked
            }
        }
        _ => Verdict::NoMatch,
    };
    Matches {
        candidates,
        verdict,
    }
}

/// Smaller is better.
fn preference(release: &Release, preferences: &Preferences) -> impl Ord + use<> {
    let is_preferred = |country| preferences.countries.contains(country);
    (
        !release.is_official,
        !release.countries.iter().any(is_preferred),
        // Without a date, it's last. A year alone comes after all its days,
        // because someone took more care with the others.
        Reverse(
            release
                .date
                .as_ref()
                .map(|date| Reverse(format!("{date:9<10}"))),
        ),
    )
}

/// Whether something speaks against the first candidate, which is the one from
/// the files.
fn doubt_id(candidates: &[Candidate]) -> Option<IdDoubt> {
    let (current, others) = candidates.split_first()?;
    let current = &current.comparison;
    if !current.is_complete() {
        return Some(IdDoubt::Tracks);
    }
    if current.barcode != Agreement::Different {
        return None;
    }
    let fits_better = |other: &Candidate| {
        let other = &other.comparison;
        let Some(difference) = other.typical_difference() else {
            return false;
        };
        other.is_complete()
            && other.barcode == Agreement::Same
            && difference.as_secs_f64() <= 1.0
            && current
                .typical_difference()
                .is_none_or(|current| current.as_secs_f64() > difference.as_secs_f64() + 0.5)
    };
    let better = others.iter().position(fits_better)?;
    Some(IdDoubt::Better(better + 1))
}
