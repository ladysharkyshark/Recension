//! The list of pages on the left.

use gpui_kit::assets::IconName;
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::{ActiveTheme, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Pixels, div, px};
use recension_engine::core::problem::ProblemKind;

use crate::main_window::MainWindow;
use crate::problems::title;

pub const WIDTH: Pixels = px(212.);

/// What the middle of the window shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    Artists,
    #[default]
    Albums,
    Tracks,
    ToFix(ProblemKind),
}

impl Page {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Artists => "Artists",
            Self::Albums => "Albums",
            Self::Tracks => "Tracks",
            Self::ToFix(kind) => title(kind),
        }
    }
}

impl MainWindow {
    pub fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let library = [
            (Page::Artists, IconName::User, self.artists.all.len()),
            (
                Page::Albums,
                IconName::DiscAlbum,
                self.library.albums().len(),
            ),
            (Page::Tracks, IconName::Music, self.library.tracks().len()),
        ]
        .map(|(page, icon, count)| self.sidebar_item(page, count, cx).icon(icon));
        let to_fix = ProblemKind::ALL.iter().zip(self.counts);
        let to_fix = to_fix.map(|(&kind, count)| {
            let color = if count > 0 {
                cx.theme().warning
            } else {
                cx.theme().border
            };
            // Filled, so the outline doesn't matter.
            let dot = Icon::new(IconName::CircleSmall).text_color(color);
            self.sidebar_item(Page::ToFix(kind), count, cx).icon(dot)
        });
        Sidebar::new("sidebar")
            .collapsible(false)
            .w(WIDTH)
            .child(SidebarGroup::new("Library").child(SidebarMenu::new().children(library)))
            .child(SidebarGroup::new("To fix").child(SidebarMenu::new().children(to_fix)))
    }

    fn sidebar_item(&self, page: Page, count: usize, cx: &mut Context<Self>) -> SidebarMenuItem {
        SidebarMenuItem::new(page.title())
            .id(page.title())
            .active(self.page == page)
            .suffix(move |_, cx| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(thousands(count))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.show(page, cx)))
    }
}

/// Writes a number like `14,880`.
pub fn thousands(number: usize) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_thousands() {
        assert_eq!(
            [0, 999, 1000, 14_880, 1_234_567].map(thousands),
            ["0", "999", "1,000", "14,880", "1,234,567"]
        );
    }
}
