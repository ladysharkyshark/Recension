//! Everything about the selected album or track.

use std::path::Path;
use std::sync::Arc;

use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, ElementId, TestSupportExt, div, px, uniform_list};
use recension_engine::core::library::{Library, LibraryTrack};
use recension_engine::core::tags::{Entry, Key};
use recension_engine::core::text::{count, duration, printable};

use crate::main_window::MainWindow;

/// A position in the library's lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selected {
    Album(usize),
    Track(usize),
    Unreadable(usize),
}

pub fn render(
    library: &Arc<Library>,
    selected: Option<Selected>,
    cx: &mut Context<MainWindow>,
) -> AnyElement {
    let content = match selected {
        None => h_flex()
            .size_full()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child("Select something to see its details")
            .into_any_element(),
        Some(Selected::Album(position)) => album(library, position, cx),
        Some(Selected::Track(position)) => track(library, position, cx),
        Some(Selected::Unreadable(position)) => {
            let file = &library.unreadable()[position];
            fields(
                [("File", path(&file.path)), ("Error", file.error.clone())],
                cx,
            )
        }
    };
    div()
        .id("details")
        .size_full()
        .p_4()
        .child(content)
        .into_any_element()
}

fn album(library: &Arc<Library>, position: usize, cx: &mut Context<MainWindow>) -> AnyElement {
    let album = &library.albums()[position];
    let year = album.year.map(|year| year.to_string());
    let details = fields(
        [
            ("Artist", album.artist.clone().unwrap_or_default()),
            ("Year", year.unwrap_or_default()),
            ("Folder", path(&album.folder)),
            ("Covers", paths(&album.covers)),
            ("Album ID", album.musicbrainz_id.clone().unwrap_or_default()),
            ("Problems", library.describe_problems(album)),
            ("Tracks", album.tracks.len().to_string()),
        ],
        cx,
    );

    let first = album.tracks.start;
    let library = Arc::clone(library);
    // Everything without tags in one folder counts as one album, so this can be
    // a long list.
    let tracks = uniform_list(
        "album-tracks",
        album.tracks.len(),
        cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
            range
                .map(|index| album_track(&library, first + index, cx))
                .collect::<Vec<_>>()
        }),
    );
    v_flex()
        .size_full()
        .gap_4()
        .child(heading(album.title.as_deref().unwrap_or("No title")))
        .child(details)
        .child(tracks.flex_1().min_h_0())
        .into_any_element()
}

/// One line in an album's list of tracks.
fn album_track(library: &Library, position: usize, cx: &mut Context<MainWindow>) -> AnyElement {
    let track = &library.tracks()[position];
    let muted = cx.theme().muted_foreground;
    let title = track.track.tags.first(Key::Title).map(printable);
    h_flex()
        .id(("album-track", position))
        .test_support()
        .w_full()
        .h_8()
        .text_sm()
        .px_2()
        .gap_3()
        .rounded_md()
        .cursor_pointer()
        .hover(|line| line.bg(cx.theme().list_hover))
        .on_click(cx.listener(move |this, _, _, cx| this.select(Selected::Track(position), cx)))
        .child(
            div()
                .w(px(40.))
                .flex_none()
                .text_color(muted)
                .child(track.position().unwrap_or_default()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(title.unwrap_or_else(|| path(&track.track.path))),
        )
        .when(!track.problems.is_empty(), |line| {
            line.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(count(track.problems.len(), "problem")),
            )
        })
        .child(
            div()
                .flex_none()
                .text_color(muted)
                .child(duration(track.track.audio.duration)),
        )
        .into_any_element()
}

fn track(library: &Library, position: usize, cx: &mut Context<MainWindow>) -> AnyElement {
    let LibraryTrack {
        track,
        album,
        lyrics,
        ..
    } = &library.tracks()[position];
    let album = *album;
    let title = track.tags.first(Key::Title).unwrap_or("No title");
    let embedded = if track.audio.has_picture { "Yes" } else { "No" };
    let details = [
        ("File", path(&track.path)),
        ("Format", track.audio.to_string()),
        ("Length", duration(track.audio.duration)),
        ("Lyrics files", paths(lyrics)),
        ("Embedded cover", embedded.to_owned()),
        ("Problems", library.tracks()[position].describe_problems()),
    ];
    let tags = track.tags.entries().iter().map(|entry| match entry {
        Entry::Field { name, value } => {
            // Lyrics have many lines, and those should stay.
            let lines: Vec<_> = value.lines().map(printable).collect();
            (printable(name), lines.join("\n"))
        }
        Entry::Malformed(bytes) => ("Damaged".to_owned(), bytes.escape_ascii().to_string()),
    });
    v_flex()
        .id("track-details")
        .size_full()
        .gap_4()
        .child(heading(title))
        .child(fields(details, cx))
        .child(
            h_flex().child(
                Button::new("show-album")
                    .label("Show album")
                    .small()
                    .outline()
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.select(Selected::Album(album), cx)),
                    ),
            ),
        )
        .child(heading("Tags"))
        .child(fields(tags, cx))
        .overflow_y_scrollbar()
        .into_any_element()
}

fn heading(text: &str) -> impl IntoElement {
    Label::new(printable(text))
        .id(ElementId::Name(format!("heading-{text}").into()))
        .selectable(true)
        .text_lg()
}

/// Names on the left, and values that can be selected and copied on the right.
fn fields<N: Into<String>>(fields: impl IntoIterator<Item = (N, String)>, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let lines = fields
        .into_iter()
        .enumerate()
        .map(|(index, (name, value))| {
            let value = if value.is_empty() {
                "–".to_owned()
            } else {
                value
            };
            h_flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .w(px(130.))
                        .flex_none()
                        .text_color(muted)
                        .child(name.into()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(value).id(("value", index)).selectable(true)),
                )
        });
    v_flex()
        .gap_1()
        .text_sm()
        .children(lines)
        .into_any_element()
}

fn path(path: &Path) -> String {
    match path.to_string_lossy() {
        text if text.is_empty() => ".".to_owned(),
        text => printable(&text),
    }
}

fn paths(paths: &[impl AsRef<Path>]) -> String {
    let paths: Vec<_> = paths.iter().map(|p| path(p.as_ref())).collect();
    paths.join("\n")
}
