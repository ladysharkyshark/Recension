//! Problems in a few words.

use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Rgba, SharedString, div, px, rgb};
use recension_engine::core::library::{Album, Library};
use recension_engine::core::problem::ProblemKind;

/// What the page for a kind of problem is called.
pub const fn title(kind: ProblemKind) -> &'static str {
    match kind {
        ProblemKind::Lyrics => "Lyrics",
        ProblemKind::Cover => "Covers",
        ProblemKind::MusicBrainz => "MusicBrainz IDs",
        ProblemKind::Format => "Format",
        ProblemKind::Tags => "Tags",
        ProblemKind::Unreadable => "Unreadable",
    }
}

/// Whether the page that changes albums can do something about it.
pub const fn can_fix(kind: ProblemKind) -> bool {
    match kind {
        ProblemKind::Lyrics | ProblemKind::Cover | ProblemKind::MusicBrainz | ProblemKind::Tags => {
            true
        }
        ProblemKind::Format | ProblemKind::Unreadable => false,
    }
}

/// Everything there is to fix about an album, short enough for its cover.
pub fn summary(library: &Library, album: &Album) -> Option<SharedString> {
    match library.problem_kinds(album)[..] {
        [] => None,
        [(kind, count)] => Some(label(kind, count)),
        ref kinds => Some(format!("{} to fix", kinds.len()).into()),
    }
}

/// One kind of problem, and how many tracks have it.
pub fn label(kind: ProblemKind, count: usize) -> SharedString {
    match kind {
        ProblemKind::Lyrics => format!("Lyrics {count}").into(),
        ProblemKind::Cover => "No cover".into(),
        ProblemKind::MusicBrainz => "No IDs".into(),
        ProblemKind::Format => "Convert".into(),
        ProblemKind::Tags => format!("Tags {count}").into(),
        ProblemKind::Unreadable => "Unreadable".into(),
    }
}

/// The colours of a small yellow label and its text.
pub fn badge_colors(cx: &App) -> (Rgba, Rgba) {
    // The theme only has one yellow, and text on it would be hard to read.
    if cx.theme().is_dark() {
        (rgb(0x0042_2006), rgb(0x00fd_e68a))
    } else {
        (rgb(0x00fe_f3c7), rgb(0x0071_3f12))
    }
}

/// A small yellow label.
pub fn badge(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let (background, color) = badge_colors(cx);
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .text_xs()
        .font_medium()
        .whitespace_nowrap()
        .bg(background)
        .text_color(color)
        .child(text.into())
        .into_any_element()
}
