//! A long list of files, and what happens to each.

use std::ops::Range;
use std::path::Path;

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, StyledExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, SharedString, TestSupportExt, UniformListScrollHandle, div, px,
    uniform_list,
};
use recension_engine::core::text::printable;

use crate::main_window::MainWindow;

#[derive(Clone)]
pub struct Line {
    what: SharedString,
    file: SharedString,
    details: SharedString,
    /// Whether this needs attention.
    is_warning: bool,
    /// Whether this is about the lines below.
    is_heading: bool,
}

impl Line {
    pub fn new(what: &'static str, file: &Path, details: &str) -> Self {
        Self {
            what: what.into(),
            file: printable(&file.to_string_lossy()).into(),
            details: printable(details).into(),
            is_warning: false,
            is_heading: false,
        }
    }

    pub fn warning(what: &'static str, file: &Path, details: &str) -> Self {
        Self {
            is_warning: true,
            ..Self::new(what, file, details)
        }
    }

    pub fn heading(title: &str) -> Self {
        Self {
            is_heading: true,
            ..Self::new("", Path::new(title), "")
        }
    }
}

/// The list, and where it is.
#[derive(Default)]
pub struct Lines {
    lines: Vec<Line>,
    scroll: UniformListScrollHandle,
}

impl Lines {
    pub fn new(lines: Vec<Line>) -> Self {
        Self {
            lines,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Draws them in the rest of a page. `find` has to return these ones again.
    pub fn render(
        &self,
        id: &'static str,
        find: fn(&MainWindow) -> &Self,
        cx: &mut Context<MainWindow>,
    ) -> AnyElement {
        let rows = cx.processor(move |this, range: Range<usize>, _, cx| {
            let theme = cx.theme();
            let (muted, warning) = (theme.muted_foreground, theme.warning);
            let rows = find(this).lines[range.clone()].iter().zip(range);
            let rows = rows.map(|(line, index)| {
                let label = format!("{} {} {}", line.what, line.file, line.details);
                h_flex()
                    .id((id, index))
                    .test_support()
                    .aria_label(SharedString::from(label))
                    .w_full()
                    .h(px(28.))
                    .px_7()
                    .gap_3()
                    .text_sm()
                    .when(line.is_heading, |row| row.font_semibold())
                    .when(!line.is_heading, |row| {
                        row.child(
                            div()
                                .w(px(72.))
                                .flex_none()
                                .text_color(if line.is_warning { warning } else { muted })
                                .child(line.what.clone()),
                        )
                    })
                    .child(div().min_w_0().truncate().child(line.file.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(line.details.clone()),
                    )
            });
            rows.collect::<Vec<_>>()
        });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                uniform_list("lines", self.lines.len(), rows)
                    .track_scroll(&self.scroll)
                    .size_full(),
            )
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }
}
