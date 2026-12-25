//! The list of pages on the left.

use gpui_kit::assets::IconName;
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Pixels, Role, TestSupportExt, div, px};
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
    /// Not in the sidebar, because it's about one album.
    Release,
    /// Only in the sidebar while something is open.
    Edit,
    Import,
    LossyCopy,
    Settings,
}

impl Page {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Artists => "Artists",
            Self::Albums => "Albums",
            Self::Tracks => "Tracks",
            Self::ToFix(kind) => title(kind),
            Self::Release => "Release",
            Self::Edit => "Edit",
            Self::Import => "Import",
            Self::LossyCopy => "Lossy copy",
            Self::Settings => "Settings",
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
        let footer = v_flex()
            .w_full()
            .when(self.editing.is_open(), |footer| {
                footer.child(self.footer_item("edit", Page::Edit, IconName::Pencil, cx))
            })
            .child(
                self.footer_item("import", Page::Import, IconName::Import, cx)
                    .children(self.importing.status().map(|status| {
                        div()
                            .flex_1()
                            .text_right()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(status)
                    })),
            )
            .child(self.footer_item("lossy-copy", Page::LossyCopy, IconName::Smartphone, cx))
            .child(self.footer_item("settings", Page::Settings, IconName::Settings, cx));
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
            .footer(footer)
            .child(SidebarGroup::new("Library").child(SidebarMenu::new().children(library)))
            .child(SidebarGroup::new("To fix").child(SidebarMenu::new().children(to_fix)))
    }

    /// Like the kit's items, which can't be in the footer.
    fn footer_item(
        &self,
        id: &'static str,
        page: Page,
        icon: IconName,
        cx: &mut Context<Self>,
    ) -> impl ParentElement + IntoElement + use<> {
        let is_open = self.page == page;
        let theme = cx.theme();
        let (accent, foreground) = (theme.sidebar_accent, theme.sidebar_accent_foreground);
        h_flex()
            .id(id)
            .test_support()
            .role(Role::Button)
            .aria_label(page.title())
            .w_full()
            .h(px(28.))
            .px_2()
            .gap_2()
            .rounded(theme.radius)
            .text_sm()
            .cursor_pointer()
            .hover(|item| item.bg(accent.opacity(0.8)).text_color(foreground))
            .when(is_open, |item| item.bg(accent).text_color(foreground))
            .on_click(cx.listener(move |this, _, _, cx| this.show(page, cx)))
            .child(Icon::new(icon))
            .child(page.title())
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
