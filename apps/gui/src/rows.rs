//! What the big table shows.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme, SelectionKey, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, Pixels, SharedString, Window, div, px};
use recension_engine::core::library::{Album, Library};
use recension_engine::core::tags::Key;
use recension_engine::core::text::{duration, printable};

use crate::covers::{self, CoverStore};
use crate::problems::{badge, label};

/// What each row is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    Album,
    Track,
    Unreadable,
}

impl Kind {
    /// The columns, with their widths until someone changes them.
    const fn columns(self) -> &'static [(&'static str, f32)] {
        match self {
            Self::Album => &[
                ("Album", 285.),
                ("Year", 60.),
                ("Tracks", 65.),
                ("Format", 125.),
                ("To fix", 190.),
            ],
            Self::Track => &[
                ("Artist", 160.),
                ("Album", 180.),
                ("Title", 200.),
                ("Length", 65.),
                ("To fix", 215.),
            ],
            Self::Unreadable => &[("File", 460.), ("Error", 360.)],
        }
    }
}

/// The rows of the table, as positions in the library's lists.
#[derive(Default)]
pub struct Rows {
    pub library: Arc<Library>,
    pub kind: Kind,
    pub positions: Vec<usize>,
    pub covers: Option<Entity<CoverStore>>,
    /// Column widths that the user changed.
    pub widths: HashMap<Kind, Vec<Pixels>>,
}

impl Rows {
    fn text(&self, row: usize, column: usize) -> String {
        let Some(&position) = self.positions.get(row) else {
            return String::new();
        };
        let text = match self.kind {
            Kind::Album => {
                let album = &self.library.albums()[position];
                match column {
                    0 => {
                        let (title, artist) = names(album);
                        format!("{title}, {artist}")
                    }
                    1 => album.year.map(|year| year.to_string()).unwrap_or_default(),
                    2 => album.tracks.len().to_string(),
                    3 => short_format(&self.library, album),
                    _ => self.library.describe_problems(album),
                }
            }
            Kind::Track => {
                let track = &self.library.tracks()[position];
                let tag = |key| track.track.tags.first(key).unwrap_or_default().to_owned();
                match column {
                    0 => tag(Key::Artist),
                    1 => tag(Key::Album),
                    2 => tag(Key::Title),
                    3 => duration(track.track.audio.duration),
                    _ => track.describe_problems(),
                }
            }
            Kind::Unreadable => {
                let file = &self.library.unreadable()[position];
                match column {
                    0 => file.path.to_string_lossy().into_owned(),
                    _ => file.error.clone(),
                }
            }
        };
        printable(&text)
    }

    /// Albums have more to show than text.
    fn album_cell(
        &self,
        position: usize,
        column: usize,
        window: &Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Option<AnyElement> {
        let album = &self.library.albums()[position];
        let muted = cx.theme().muted_foreground;
        match column {
            0 => {
                let (title, artist) = names(album);
                let covers = self.covers.as_ref()?;
                Some(
                    h_flex()
                        .w_full()
                        .gap_3()
                        .child(covers::render(covers, position, px(32.), window, cx))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .line_height(px(17.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .font_medium()
                                        .child(printable(title)),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(printable(artist)),
                                ),
                        )
                        .into_any_element(),
                )
            }
            4 => {
                let kinds = self.library.problem_kinds(album);
                let badges = kinds
                    .into_iter()
                    .map(|(kind, count)| badge(label(kind, count), cx));
                let cell = h_flex().gap_1().children(badges);
                Some(cell.into_any_element())
            }
            _ => None,
        }
    }
}

fn names(album: &Album) -> (&str, &str) {
    let title = album.title.as_deref().unwrap_or("No title");
    let artist = album.artist.as_deref().unwrap_or("Various artists");
    (title, artist)
}

impl TableDelegate for Rows {
    fn columns_count(&self, _: &App) -> usize {
        self.kind.columns().len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.positions.len()
    }

    fn column(&self, index: usize, _: &App) -> Column {
        let (name, default) = self.kind.columns()[index];
        let changed = self.widths.get(&self.kind);
        let width = changed.and_then(|widths| widths.get(index).copied());
        Column::new(name, name)
            .width(width.unwrap_or(px(default)))
            .max_width(px(2000.))
            .movable(false)
    }

    /// Keeps the selected row selected while the search changes.
    fn row_key(&self, row: usize, _: &App) -> Option<SelectionKey> {
        self.positions.get(row).map(|&position| position.into())
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if let (Kind::Album, Some(&position)) = (self.kind, self.positions.get(row))
            && let Some(cell) = self.album_cell(position, column, window, cx)
        {
            return cell;
        }
        let is_last = column + 1 == self.kind.columns().len();
        div()
            .w_full()
            .truncate()
            .text_sm()
            .when(is_last, |cell| cell.text_color(cx.theme().muted_foreground))
            .child(self.text(row, column))
            .into_any_element()
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        Some(self.text(row, column).into())
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        h_flex()
            .size_full()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child("Nothing matches")
    }
}

/// Like `FLAC 16/44.1`, which fits in a column.
fn short_format(library: &Library, album: &Album) -> String {
    let Some(audio) = library.shared_format(album) else {
        return "Mixed".to_owned();
    };
    let rate = f64::from(audio.sample_rate) / 1000.;
    match audio.bit_depth {
        Some(depth) => format!("{} {depth}/{rate}", audio.codec),
        None => format!("{} {rate}", audio.codec),
    }
}
