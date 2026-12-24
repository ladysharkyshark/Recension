//! The narrow lists on the artists page and the pages with things to fix.

use std::ops::Range;

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, FocusHandle, KeyDownEvent, Length, ScrollStrategy, Stateful,
    TestSupportExt, UniformListScrollHandle, Window, div, uniform_list,
};

use crate::main_window::MainWindow;

/// Where a list is.
pub struct List {
    id: &'static str,
    width: Length,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl List {
    pub fn new(id: &'static str, width: impl Into<Length>, cx: &mut Context<MainWindow>) -> Self {
        Self {
            id,
            width: width.into(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    pub fn show(&self, row: usize) {
        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
    }

    /// Draws a list where the arrow keys work.
    ///
    /// `current` is the selected row, and `go_to` selects another one.
    pub fn render(
        &self,
        count: usize,
        current: Option<usize>,
        go_to: fn(&mut MainWindow, usize, &mut Context<MainWindow>),
        row: fn(&MainWindow, usize, &mut Window, &mut Context<MainWindow>) -> Stateful<Div>,
        cx: &mut Context<MainWindow>,
    ) -> AnyElement {
        let rows = cx.processor(move |this, range: Range<usize>, window, cx| {
            let rows = range.map(|index| {
                let is_current = current == Some(index);
                let theme = cx.theme();
                let (accent, border) = (theme.list_active, theme.border);
                let hover = theme.list_hover;
                h_flex()
                    .w_full()
                    .border_b_1()
                    .border_color(border)
                    .cursor_pointer()
                    .map(|row| match is_current {
                        true => row.bg(accent),
                        false => row.hover(|row| row.bg(hover)),
                    })
                    .child(
                        row(this, index, window, cx)
                            .test_support()
                            .w_full()
                            .aria_selected(is_current)
                            .on_click(cx.listener(move |this, _, _, cx| go_to(this, index, cx))),
                    )
            });
            rows.collect::<Vec<_>>()
        });
        div()
            .id(self.id)
            .test_support()
            .relative()
            .w(self.width)
            .h_full()
            .flex_none()
            .border_r_1()
            .border_color(cx.theme().border)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let Some(last) = count.checked_sub(1) else {
                    return;
                };
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let next = match (event.keystroke.key.as_str(), current) {
                    ("home", _) | ("up" | "down", None) => 0,
                    ("end", _) => last,
                    ("up", Some(current)) => current.saturating_sub(1),
                    ("down", Some(current)) => (current + 1).min(last),
                    _ => return,
                };
                cx.stop_propagation();
                go_to(this, next, cx);
            }))
            .child(
                uniform_list("rows", count, rows)
                    .track_scroll(&self.scroll)
                    .size_full(),
            )
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }
}
