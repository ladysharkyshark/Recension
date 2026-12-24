//! What the big table shows.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme, SelectionKey, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Pixels, SharedString, Window, div, px};
use recension_engine::core::library::Library;
use recension_engine::core::tags::Key;
use recension_engine::core::text::{duration, printable};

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
                ("Artist", 180.),
                ("Year", 55.),
                ("Album", 220.),
                ("Tracks", 65.),
                ("Problems", 300.),
            ],
            Self::Track => &[
                ("Artist", 160.),
                ("Album", 180.),
                ("Title", 200.),
                ("Length", 65.),
                ("Problems", 215.),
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
                    0 => album.artist.clone().unwrap_or_default(),
                    1 => album.year.map(|year| year.to_string()).unwrap_or_default(),
                    2 => album.title.clone().unwrap_or_default(),
                    3 => album.tracks.len().to_string(),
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
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let is_last = column + 1 == self.kind.columns().len();
        div()
            .w_full()
            .truncate()
            .when(is_last, |cell| cell.text_color(cx.theme().muted_foreground))
            .child(self.text(row, column))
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
