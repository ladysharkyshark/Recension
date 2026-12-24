//! Everyone in the library, and the albums they're on.

use gpui_kit::component::button::{Toggle, ToggleGroup, ToggleVariants};
use gpui_kit::component::{ActiveTheme, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Stateful, Window, div, px};
use recension_engine::core::library::{AlbumOrder, Artist, Library};
use recension_engine::core::text::{count, printable};

use crate::covers;
use crate::list::List;
use crate::main_window::MainWindow;

/// The state of the artists page.
pub struct Artists {
    /// Whether this is about the artists of tracks, not of albums.
    by_track: bool,
    pub all: Vec<Artist>,
    /// Which of them match the search.
    shown: Vec<usize>,
    /// Whose albums to show, as a position in `all`.
    current: Option<usize>,
    list: List,
}

impl Artists {
    pub fn new(cx: &mut Context<MainWindow>) -> Self {
        Self {
            by_track: false,
            all: Vec::new(),
            shown: Vec::new(),
            current: None,
            list: List::new("artists", px(236.), cx),
        }
    }

    /// Finds everyone in a library. Whoever was selected stays that way.
    pub fn load(&mut self, library: &Library) {
        let old = self.current().map(|artist| artist.name.clone());
        self.all = if self.by_track {
            library.track_artists()
        } else {
            library.album_artists()
        };
        self.current = old.and_then(|name| self.all.iter().position(|artist| artist.name == name));
    }

    /// Selects someone who is on this album, unless that's already the case.
    pub fn go_to_artist_of(&mut self, album: usize) {
        let is_on_it = |artist: &Artist| artist.albums.contains(&album);
        if !self.current().is_some_and(is_on_it) {
            self.current = self.all.iter().position(is_on_it);
        }
    }

    /// Shows only who matches, and returns their albums, or those of the first
    /// one if the current one doesn't match.
    pub fn search(&mut self, text: &str, library: &Library) -> Vec<usize> {
        let all = self.all.iter().enumerate();
        self.shown = all
            .filter(|(_, artist)| artist.matches(text))
            .map(|(position, _)| position)
            .collect();
        let is_shown = |current: &usize| self.shown.contains(current);
        self.current = self
            .current
            .filter(is_shown)
            .or_else(|| self.shown.first().copied());
        if let Some(row) = self.row() {
            self.list.show(row);
        }
        let mut albums = self
            .current()
            .map(|artist| artist.albums.clone())
            .unwrap_or_default();
        library.sort_albums(&mut albums, AlbumOrder::Year);
        albums
    }

    pub fn current(&self) -> Option<&Artist> {
        self.current.map(|current| &self.all[current])
    }

    /// Someone whose tracks are only a part of their albums.
    pub fn guest(&self) -> Option<&Artist> {
        self.current().filter(|_| self.by_track)
    }

    fn row(&self) -> Option<usize> {
        self.shown
            .iter()
            .position(|&shown| Some(shown) == self.current)
    }

    pub const fn shown(&self) -> usize {
        self.shown.len()
    }
}

impl MainWindow {
    pub fn render_artists(&self, cx: &mut Context<Self>) -> AnyElement {
        let artists = &self.artists;
        let list = artists.list.render(
            artists.shown.len(),
            artists.row(),
            |this, row, cx| {
                this.artists.current = Some(this.artists.shown[row]);
                this.update_rows(cx);
            },
            Self::render_artist_row,
            cx,
        );
        let page = artists.current().map(|artist| {
            let details = format!(
                "{}, {}",
                count(artist.albums.len(), "album"),
                count(artist.tracks.len(), "track")
            );
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(
                    v_flex()
                        .flex_none()
                        .px_5()
                        .pt_4()
                        .pb_1()
                        .child(
                            div()
                                .text_2xl()
                                .font_semibold()
                                .truncate()
                                .child(name(artist)),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(details),
                        ),
                )
                .child(div().flex_1().min_h_0().child(self.render_shelf(cx)))
        });
        h_flex()
            .size_full()
            .items_start()
            .child(list)
            .children(page)
            .into_any_element()
    }

    fn render_artist_row(
        &self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let artist = &self.artists.all[self.artists.shown[row]];
        h_flex()
            .id(("artist-row", row))
            .aria_label(name(artist))
            .h(px(42.))
            .px_3()
            .gap_3()
            .text_sm()
            .child(covers::render(
                &self.covers,
                artist.albums[0],
                px(30.),
                window,
                cx,
            ))
            .child(div().flex_1().min_w_0().truncate().child(name(artist)))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(artist.albums.len().to_string()),
            )
    }

    /// Switches between the artists of albums and those of tracks.
    pub fn render_artist_switch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let by_track = self.artists.by_track;
        ToggleGroup::new("artists-of")
            .segmented()
            .outline()
            .single()
            .accessibility_label("Kind of artist")
            .child(
                Toggle::new("album-artists")
                    .label("Album artist")
                    .checked(!by_track),
            )
            .child(
                Toggle::new("track-artists")
                    .label("Track artist")
                    .checked(by_track),
            )
            .on_click(cx.listener(|this, checked: &Vec<bool>, _, cx| {
                // Clicking the current one unchecks it. Just stay there.
                if let Some(index) = checked.iter().position(|&checked| checked) {
                    this.artists.by_track = index == 1;
                    this.artists.load(&this.library);
                    this.update_rows(cx);
                }
                cx.notify();
            }))
    }
}

fn name(artist: &Artist) -> String {
    printable(artist.name.as_deref().unwrap_or("No artist"))
}
