//! Albums as covers next to each other.

use std::ops::Range;

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, ElementExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, Context, FocusHandle, FontWeight, KeyDownEvent, Pixels,
    Point, ScrollStrategy, ShapedLine, SharedString, TestSupportExt, TextAlign, TextStyle,
    TruncateFrom, UniformListScrollHandle, Window, canvas, div, fill, point, px, quad, size,
    transparent_black, uniform_list,
};
use recension_engine::core::text::printable;

use crate::covers::{self, Cover};
use crate::info::Selected;
use crate::main_window::MainWindow;
use crate::problems::{badge_colors, summary};
use crate::sidebar::Page;

/// The width and height of a cover.
const COVER: Pixels = px(140.);
/// The least space between covers.
const GAP: Pixels = px(16.);
/// The space around all of them.
const MARGIN: Pixels = px(20.);
/// From one row of covers to the next.
const ROW: Pixels = px(198.);

/// The ring around the selected one needs some room.
const SPACE_ABOVE: Pixels = px(12.);

/// Where the shelf is, and how large.
pub struct Shelf {
    pub scroll: UniformListScrollHandle,
    pub focus: FocusHandle,
    width: Pixels,
}

impl Shelf {
    pub fn new(cx: &mut Context<MainWindow>) -> Self {
        Self {
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            width: px(0.),
        }
    }

    /// Scrolls to an album, counted from the first one on the shelf.
    pub fn show(&self, index: usize) {
        let row = index / self.columns();
        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
    }

    /// How many albums fit next to each other.
    fn columns(&self) -> usize {
        let fitting = (self.width - MARGIN * 2. + GAP) / (COVER + GAP);
        (fitting as usize).max(1)
    }

    /// The space between them, which uses up what's left of the width.
    fn gap(&self) -> Pixels {
        let columns = self.columns();
        if columns == 1 {
            return GAP;
        }
        (self.width - MARGIN * 2. - COVER * columns as f32) / (columns - 1) as f32
    }
}

impl MainWindow {
    pub fn render_shelf(&self, cx: &mut Context<Self>) -> AnyElement {
        let columns = self.shelf.columns();
        let rows = self.albums.len().div_ceil(columns);
        let list = uniform_list(
            "shelf-rows",
            rows,
            cx.processor(move |this, rows: Range<usize>, window, cx| {
                rows.map(|row| this.render_shelf_row(row, window, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.shelf.scroll)
        .size_full();
        let view = cx.entity();
        div()
            .id("shelf")
            .test_support()
            .relative()
            .size_full()
            .track_focus(&self.shelf.focus)
            .on_key_down(cx.listener(Self::on_shelf_key))
            .on_prepaint(move |bounds, window, cx| {
                let width = bounds.size.width;
                if view.read(cx).shelf.width != width {
                    let view = view.clone();
                    window.defer(cx, move |_, cx| {
                        view.update(cx, |this, cx| {
                            this.shelf.width = width;
                            cx.notify();
                        });
                    });
                }
            })
            .child(list)
            .vertical_scrollbar(&self.shelf.scroll)
            .into_any_element()
    }

    fn render_shelf_row(
        &self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let columns = self.shelf.columns();
        let first = row * columns;
        let last = (first + columns).min(self.albums.len());
        h_flex()
            .h(ROW)
            .w_full()
            .items_start()
            .px(MARGIN)
            .pt(SPACE_ABOVE)
            .gap(self.shelf.gap())
            .children(
                self.albums[first..last]
                    .iter()
                    .map(|&album| self.render_shelf_album(album, window, cx)),
            )
            .into_any_element()
    }

    fn render_shelf_album(
        &self,
        position: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let album = &self.library.albums()[position];
        let is_selected = self.selected_album() == Some(position);
        let title: SharedString = printable(album.title.as_deref().unwrap_or("No title")).into();
        let below = if self.page == Page::Artists {
            // The artist is above all of them.
            album.year.map(|year| year.to_string()).unwrap_or_default()
        } else {
            printable(album.artist.as_deref().unwrap_or("Various artists"))
        };
        let cover = covers::find(&self.covers, position, COVER, window, cx);
        let is_missing = matches!(cover, Cover::Missing);
        let picture = is_missing.then(|| covers::draw(&cover, COVER, cx));
        let tile = Tile {
            cover,
            is_selected,
            title: title.clone(),
            below: below.into(),
            problems: summary(&self.library, album),
        };
        div()
            .id(("album", position))
            .test_support()
            .aria_label(title)
            .w(COVER)
            .h(ROW - SPACE_ABOVE)
            .flex_none()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select(Selected::Album(position), cx);
            }))
            .children(picture)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, (), window, cx| tile.paint(bounds.origin, window, cx),
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .into_any_element()
    }

    fn on_shelf_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let Some(last) = self.albums.len().checked_sub(1) else {
            return;
        };
        let selected = self.selected_album();
        let current = self
            .albums
            .iter()
            .position(|&album| Some(album) == selected);
        let columns = self.shelf.columns();
        let next = match (event.keystroke.key.as_str(), current) {
            ("home", _) | ("left" | "right" | "up" | "down", None) => 0,
            ("end", _) => last,
            ("left", Some(current)) => current.saturating_sub(1),
            ("right", Some(current)) => (current + 1).min(last),
            ("up", Some(current)) => current.checked_sub(columns).unwrap_or(current),
            // The last row can be shorter.
            ("down", Some(current)) if current / columns < last / columns => {
                (current + columns).min(last)
            }
            ("down", Some(current)) => current,
            _ => return,
        };
        cx.stop_propagation();
        self.shelf.show(next);
        self.select(Selected::Album(self.albums[next]), cx);
    }
}

/// What there is to see of an album.
///
/// A large window shows a hundred of them, and draws all of them again for every
/// step of scrolling. This paints them directly, because laying out an element
/// for each cover and text took a fifth of the time for the whole window.
struct Tile {
    cover: Cover,
    is_selected: bool,
    title: SharedString,
    below: SharedString,
    problems: Option<SharedString>,
}

impl Tile {
    fn paint(self, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let square = Bounds::new(origin, size(COVER, COVER));
        covers::paint(&self.cover, square, window, cx);
        if self.is_selected {
            window.paint_quad(quad(
                square.dilate(px(5.)),
                px(8.),
                transparent_black(),
                px(3.),
                cx.theme().list_active_border,
                BorderStyle::Solid,
            ));
        }
        let rem = window.rem_size();
        let (small, smaller) = (rem * 0.875, rem * 0.75);
        let mut style = window.text_style();
        if let Some(problems) = self.problems {
            let (background, color) = badge_colors(cx);
            style.font_weight = FontWeight::MEDIUM;
            style.color = color.into();
            let line = shape(problems, smaller, &style, COVER, window);
            let area = size(line.width() + px(12.), px(21.));
            let corner = square.top_right() + point(-px(6.) - area.width, px(6.));
            window.paint_quad(fill(Bounds::new(corner, area), background).corner_radii(px(4.)));
            write(&line, corner + point(px(6.), px(1.)), px(19.), window, cx);
        }
        style.font_weight = FontWeight::SEMIBOLD;
        style.color = cx.theme().foreground;
        let title = shape(self.title, small, &style, COVER, window);
        let below_cover = square.bottom_left() + point(px(0.), px(8.));
        write(&title, below_cover, px(18.), window, cx);
        style.font_weight = FontWeight::NORMAL;
        style.color = cx.theme().muted_foreground;
        let below = shape(self.below, smaller, &style, COVER, window);
        write(
            &below,
            below_cover + point(px(0.), px(18.)),
            px(16.),
            window,
            cx,
        );
    }
}

/// Lays out one line, and shortens it if it's too long.
fn shape(
    text: SharedString,
    font_size: Pixels,
    style: &TextStyle,
    width: Pixels,
    window: &Window,
) -> ShapedLine {
    let system = window.text_system();
    let run = [style.to_run(text.len())];
    let mut wrapper = system.line_wrapper(style.font(), font_size);
    let (text, run) = wrapper.truncate_line(text, width, "…", &run, TruncateFrom::End);
    system.shape_line(text, font_size, &run, None)
}

fn write(line: &ShapedLine, at: Point<Pixels>, height: Pixels, window: &mut Window, cx: &mut App) {
    // This only fails if a font can't be drawn, and then there's nothing to show.
    let _ = line.paint(at, height, TextAlign::Left, None, window, cx);
}
