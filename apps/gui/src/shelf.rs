//! Albums as covers next to each other.

use std::ops::Range;

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, ElementExt, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, FocusHandle, KeyDownEvent, Pixels, ScrollStrategy, SharedString,
    TestSupportExt, UniformListScrollHandle, Window, div, px, uniform_list,
};
use recension_engine::core::text::printable;

use crate::covers;
use crate::info::Selected;
use crate::main_window::MainWindow;
use crate::problems::{badge, summary};
use crate::sidebar::Page;

/// The width and height of a cover.
const COVER: Pixels = px(140.);
/// The least space between covers.
const GAP: Pixels = px(16.);
/// The space around all of them.
const MARGIN: Pixels = px(20.);
/// From one row of covers to the next.
const ROW: Pixels = px(198.);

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
            // The ring around the selected one needs some room.
            .pt(px(12.))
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
        let ring = cx.theme().list_active_border;
        v_flex()
            .id(("album", position))
            .test_support()
            .aria_label(title.clone())
            .w(COVER)
            .flex_none()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select(Selected::Album(position), cx);
            }))
            .child(
                div()
                    .relative()
                    .child(covers::render(&self.covers, position, COVER, window, cx))
                    .when(is_selected, |cover| {
                        cover.child(
                            div()
                                .absolute()
                                .top(px(-5.))
                                .left(px(-5.))
                                .size(COVER + px(10.))
                                .rounded(px(8.))
                                .border_3()
                                .border_color(ring),
                        )
                    })
                    .children(summary(&self.library, album).map(|text| {
                        div()
                            .absolute()
                            .top(px(6.))
                            .right(px(6.))
                            .child(badge(text, cx))
                    })),
            )
            .child(
                div()
                    .mt_2()
                    .text_sm()
                    .line_height(px(18.))
                    .font_semibold()
                    .truncate()
                    .child(title),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(px(16.))
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(below),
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
