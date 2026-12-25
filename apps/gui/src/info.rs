//! The page on the right, about the selected album or track.

use std::ops::Range;
use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Icon, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Hsla, Pixels, SharedString, TestSupportExt, Window, div, px, rgb,
    uniform_list, white,
};
use recension_engine::core::library::{Album, Library, LibraryTrack};
use recension_engine::core::problem::{Problem, ProblemKind};
use recension_engine::core::tags::{Entry, Key};
use recension_engine::core::text::{duration, printable};

use crate::covers::{self, Cover};
use crate::main_window::MainWindow;
use crate::sidebar::Page;

pub const WIDTH: Pixels = px(340.);
const COVER: Pixels = px(204.);

/// A position in the library's lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selected {
    Album(usize),
    Track(usize),
    Unreadable(usize),
}

/// What the lower half shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    /// Only for albums.
    #[default]
    Tracks,
    Tags,
    Files,
}

impl Tab {
    const fn title(self) -> &'static str {
        match self {
            Self::Tracks => "Tracks",
            Self::Tags => "Tags",
            Self::Files => "Files",
        }
    }
}

/// White, but not as bright as the rest of the text.
fn quiet() -> Hsla {
    white().opacity(0.8)
}

fn line() -> Hsla {
    white().opacity(0.15)
}

impl MainWindow {
    pub fn render_info(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let page = v_flex().id("info").test_support().size_full();
        let content = match self.selected {
            // Unreadable files have their own page.
            None | Some(Selected::Unreadable(_)) => {
                return page
                    .items_center()
                    .justify_center()
                    .bg(cx.theme().sidebar)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Select something to see more about it")
                    .into_any_element();
            }
            Some(Selected::Album(position)) => self.render_album(position, window, cx),
            Some(Selected::Track(position)) => self.render_track(position, window, cx),
        };

        let color = match self.info_cover(window, cx) {
            Cover::Ready(picture) => picture.color.into(),
            // Grey, like the rest of the window.
            _ => Hsla::from(rgb(0x0040_4040)),
        };
        // The same colour would glare next to a black window.
        let shade = if cx.theme().is_dark() { 0.25 } else { 0. };
        page.p_5()
            .bg(color.blend(gpui_kit::black().opacity(shade)))
            .text_color(white())
            .child(content)
            .into_any_element()
    }

    /// The large cover, or the small one until that's there.
    pub fn info_cover(&self, window: &Window, cx: &mut Context<Self>) -> Cover {
        let Some(album) = self.selected_album() else {
            return Cover::Missing;
        };
        let scale = window.scale_factor();
        self.covers
            .update(cx, |covers, cx| match covers.get(album, COVER, scale, cx) {
                Cover::Loading => covers.any_size(album).map_or(Cover::Loading, Cover::Ready),
                cover => cover,
            })
    }

    fn render_album(
        &self,
        position: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let album = &self.library.albums()[position];
        let year = album.year.map(|year| year.to_string());
        let length = minutes(self.library.duration(album).as_secs());
        let details: Vec<_> = year
            .into_iter()
            .chain([length, format(&self.library, album)])
            .collect();
        let tracks = self.library.tracks()[album.tracks.clone()].iter();
        let lacks_lyrics = |track: &&LibraryTrack| {
            let mut problems = track.problems.iter();
            problems.any(|problem| problem.kind() == ProblemKind::Lyrics)
        };
        let lacks_lyrics = tracks.filter(lacks_lyrics).count();
        let cover = self.info_cover(window, cx);
        let content = match self.tab {
            Tab::Tracks => self.render_tracks(album, cx),
            Tab::Tags => {
                let shared = self.library.shared_tags(album).into_iter();
                let tags = shared.map(|(name, value)| {
                    let value = value.map_or_else(|| "Different on each track".into(), lines);
                    (printable(&name), value)
                });
                scrolling(fields(tags))
            }
            Tab::Files => scrolling(fields([
                ("Folder".to_owned(), path(&album.folder)),
                ("Covers".to_owned(), paths(&album.covers)),
                (
                    "MusicBrainz ID".to_owned(),
                    printable(album.musicbrainz_id.as_deref().unwrap_or_default()),
                ),
                (
                    "Release to use".to_owned(),
                    self.releases
                        .picks
                        .get(&position)
                        .and_then(|pick| pick.release.as_ref())
                        .map_or_else(String::new, |release| printable(&release.details())),
                ),
                ("To fix".to_owned(), self.library.describe_problems(album)),
            ])),
        };
        v_flex()
            .size_full()
            .child(covers::draw(&cover, COVER, cx))
            .child(
                div()
                    .mt_4()
                    .child(heading(album.title.as_deref().unwrap_or("No title"))),
            )
            .children(album.artist.as_deref().map(|artist| {
                div().child(
                    Label::new(printable(artist))
                        .id("artist")
                        .text_color(white())
                        .selectable(true),
                )
            }))
            .child(
                div()
                    .mt_1()
                    .text_sm()
                    .text_color(quiet())
                    .child(details.join(", ")),
            )
            .child(
                h_flex()
                    .mt_3()
                    .gap_2()
                    .flex_wrap()
                    .when(lacks_lyrics > 0, |row| {
                        row.child(
                            button("find-lyrics", format!("Find {lacks_lyrics} lyrics")).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.fix_albums(&[position], &[ProblemKind::Lyrics], cx);
                                }),
                            ),
                        )
                    })
                    .child(button("edit-tags", "Edit").on_click(
                        cx.listener(move |this, _, _, cx| this.edit_by_hand(position, None, cx)),
                    ))
                    .child(
                        button("change-release", "Change the release").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.change_release(position, window, cx);
                            },
                        )),
                    ),
            )
            .child(self.render_tabs(&[Tab::Tracks, Tab::Tags, Tab::Files], self.tab, cx))
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }

    fn render_track(
        &self,
        position: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let LibraryTrack {
            track,
            album,
            lyrics,
            ..
        } = &self.library.tracks()[position];
        let album = *album;
        let title = track.tags.first(Key::Title).unwrap_or("No title");
        let artist = track.tags.first(Key::Artist).map(printable);
        let album_title = self.library.albums()[album].title.as_deref();
        let cover = self.info_cover(window, cx);
        // Tracks have no tracks.
        let tab = match self.tab {
            Tab::Tracks => Tab::Tags,
            tab => tab,
        };
        let content = if tab == Tab::Tags {
            fields(track.tags.entries().iter().map(|entry| match entry {
                Entry::Field { name, value } => (printable(name), lines(value.clone())),
                Entry::Malformed(bytes) => ("Damaged".to_owned(), bytes.escape_ascii().to_string()),
            }))
        } else {
            let embedded = if track.audio.has_picture { "Yes" } else { "No" };
            fields([
                ("File".to_owned(), path(&track.path)),
                ("Lyrics files".to_owned(), paths(lyrics)),
                ("Embedded cover".to_owned(), embedded.to_owned()),
                (
                    "To fix".to_owned(),
                    self.library.tracks()[position].describe_problems(),
                ),
            ])
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .id("show-album")
                    .test_support()
                    .aria_label("Show the album")
                    .gap_3()
                    .p_1()
                    .m(px(-4.))
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|link| link.bg(line()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select(Selected::Album(album), cx);
                    }))
                    .child(Icon::new(IconName::ChevronLeft))
                    .child(covers::draw(&cover, px(40.), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(printable(album_title.unwrap_or("No title"))),
                    ),
            )
            .child(div().mt_4().child(heading(title)))
            .children(artist.map(|artist| {
                div().child(
                    Label::new(artist)
                        .id("artist")
                        .text_color(white())
                        .selectable(true),
                )
            }))
            .child(div().mt_1().text_sm().text_color(quiet()).child(format!(
                "{}, {}",
                duration(track.audio.duration),
                track.audio
            )))
            .child(h_flex().mt_3().child(button("edit-tags", "Edit").on_click(
                cx.listener(move |this, _, _, cx| this.edit_by_hand(album, Some(position), cx)),
            )))
            .child(self.render_tabs(&[Tab::Tags, Tab::Files], tab, cx))
            .child(div().flex_1().min_h_0().child(scrolling(content)))
            .into_any_element()
    }

    /// The kit's tabs take their colours from the theme, which don't fit here.
    fn render_tabs(
        &self,
        tabs: &'static [Tab],
        current: Tab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        h_flex()
            .mt_4()
            .gap_4()
            .flex_none()
            .border_b_1()
            .border_color(line())
            .text_sm()
            .children(tabs.iter().map(|&tab| {
                let is_current = tab == current;
                div()
                    .id(tab.title())
                    .test_support()
                    .aria_label(tab.title())
                    .aria_selected(is_current)
                    .pb_2()
                    .mb(px(-1.))
                    .border_b_2()
                    .border_color(if is_current {
                        white()
                    } else {
                        white().opacity(0.)
                    })
                    .cursor_pointer()
                    .when(is_current, |tab| tab.font_semibold())
                    .when(!is_current, |tab| {
                        tab.text_color(quiet()).hover(|tab| tab.text_color(white()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = tab;
                        cx.notify();
                    }))
                    .child(tab.title())
            }))
    }

    fn render_tracks(&self, album: &Album, cx: &mut Context<Self>) -> AnyElement {
        let first = album.tracks.start;
        // Everything without tags in one folder counts as one album, so this can
        // be a long list.
        uniform_list(
            ("album-tracks", first),
            album.tracks.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|index| this.render_album_track(first + index, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .into_any_element()
    }

    /// One line in an album's list of tracks.
    fn render_album_track(&self, position: usize, cx: &mut Context<Self>) -> AnyElement {
        let track = &self.library.tracks()[position];
        let title = track.track.tags.first(Key::Title).map(printable);
        // Someone may only be on a few of an album's tracks.
        let is_by_others = self.page == Page::Artists
            && self
                .artists
                .guest()
                .is_some_and(|artist| !artist.tracks.contains(&position));
        h_flex()
            .id(("album-track", position))
            .test_support()
            .w_full()
            .h(px(30.))
            .text_sm()
            .gap_2()
            .border_b_1()
            .border_color(line())
            .cursor_pointer()
            .when(is_by_others, |track| track.opacity(0.5))
            .hover(|track| track.bg(line()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select(Selected::Track(position), cx);
            }))
            .child(
                div()
                    .min_w(px(20.))
                    .flex_none()
                    .text_color(quiet())
                    .child(track.position().unwrap_or_default()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(title.unwrap_or_else(|| path(&track.track.path))),
            )
            .children(track_label(track).map(|text| {
                div()
                    .flex_none()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(white())
                    .text_xs()
                    .font_medium()
                    .text_color(rgb(0x0026_2626))
                    .child(text)
            }))
            .child(
                div()
                    .flex_none()
                    .text_color(quiet())
                    .child(duration(track.track.audio.duration)),
            )
            .into_any_element()
    }
}

/// Like the kit's buttons, but white on any colour.
fn button(
    id: &'static str,
    label: impl Into<SharedString>,
) -> impl StatefulInteractiveElement + IntoElement {
    let label = label.into();
    div()
        .id(id)
        .test_support()
        .aria_label(label.clone())
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(white().opacity(0.4))
        .text_sm()
        .cursor_pointer()
        .hover(|button| button.bg(line()))
        .child(label)
}

/// What to fix about a track, in one or two words.
fn track_label(track: &LibraryTrack) -> Option<SharedString> {
    // A track without IDs has two problems, but that's one thing to fix.
    let mut kinds: Vec<_> = track
        .problems
        .iter()
        .map(|problem| problem.kind())
        .collect();
    kinds.dedup();
    Some(match kinds[..] {
        [] => return None,
        [ProblemKind::Lyrics] if track.problems[0] == Problem::NoLyrics => "No lyrics".into(),
        [ProblemKind::Lyrics] => "Unsynced".into(),
        [ProblemKind::Tags] => "Tags".into(),
        [kind] => crate::problems::label(kind, 1),
        ref kinds => format!("{} to fix", kinds.len()).into(),
    })
}

/// What the tracks of an album have in common, such as `FLAC 16-bit 44.1 kHz`.
fn format(library: &Library, album: &Album) -> String {
    let Some(audio) = library.shared_format(album) else {
        return "mixed formats".to_owned();
    };
    let rate = f64::from(audio.sample_rate) / 1000.;
    match audio.bit_depth {
        Some(depth) => format!("{} {depth}-bit {rate} kHz", audio.codec),
        None => format!("{} {rate} kHz", audio.codec),
    }
}

/// Like `43 min` or `1 h 5 min`.
fn minutes(seconds: u64) -> String {
    match (seconds.div_ceil(60) / 60, seconds.div_ceil(60) % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// Labels have the theme's colour unless told otherwise.
fn heading(text: &str) -> impl IntoElement + use<> {
    Label::new(printable(text))
        .id("heading")
        .text_color(white())
        .selectable(true)
        .text_2xl()
        .line_height(px(30.))
        .font_semibold()
}

fn scrolling(content: impl IntoElement) -> AnyElement {
    div()
        .size_full()
        .child(content)
        .overflow_y_scrollbar()
        .into_any_element()
}

/// Names, and below each a value that can be selected and copied.
fn fields(fields: impl IntoIterator<Item = (String, String)>) -> AnyElement {
    let fields: Vec<_> = fields
        .into_iter()
        .enumerate()
        .map(|(index, (name, value))| {
            let value = if value.is_empty() {
                "–".to_owned()
            } else {
                value
            };
            v_flex()
                .child(div().text_xs().opacity(0.8).child(name))
                .child(
                    Label::new(value)
                        .text_color(white())
                        .id(("value", index))
                        .selectable(true),
                )
        })
        .collect();
    v_flex()
        .py_3()
        .gap_3()
        .text_sm()
        .children(fields)
        .into_any_element()
}

/// Lyrics have many lines, and those should stay.
fn lines(value: String) -> String {
    let lines: Vec<_> = value.lines().map(printable).collect();
    lines.join("\n")
}

pub fn path(path: &Path) -> String {
    match path.to_string_lossy() {
        text if text.is_empty() => ".".to_owned(),
        text => printable(&text),
    }
}

fn paths(paths: &[impl AsRef<Path>]) -> String {
    let paths: Vec<_> = paths.iter().map(|p| path(p.as_ref())).collect();
    paths.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_are_short() {
        assert_eq!(minutes(43 * 60 - 20), "43 min");
        assert_eq!(minutes(65 * 60), "1 h 5 min");
        assert_eq!(minutes(0), "0 min");
    }
}
