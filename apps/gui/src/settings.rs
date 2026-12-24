//! The page with the settings.

use gpui_kit::component::button::{Toggle, ToggleGroup, ToggleVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, StyledExt, Theme, ThemeMode, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, TestSupportExt, Window, div, px};
use recension_engine::Engine;
use recension_engine::config::{self, Change, Config, FirstPage};

use crate::main_window::MainWindow;
use crate::sentence;

impl MainWindow {
    pub fn change_setting(&mut self, change: &Change, window: &mut Window, cx: &mut Context<Self>) {
        let is_folder = matches!(change, Change::Library(_));
        if is_folder && self.scan.is_some() {
            return;
        }
        let file = self.folders.config_file();
        let result = Config::change(&file, &self.folders, change).and_then(Engine::new);
        let error = match result {
            Ok(engine) => {
                let is_elsewhere = engine.config().library != self.engine.config().library;
                self.engine = engine;
                apply_theme(self.engine.config().theme, window, cx);
                if is_elsewhere {
                    self.start_scan(cx);
                }
                None
            }
            Err(error) => Some(sentence(&error.to_string()).into()),
        };
        if is_folder {
            self.folder.update(cx, |folder, cx| {
                folder.error = error;
                cx.notify();
            });
        } else if let Some(text) = error {
            self.show_error(text);
        }
        cx.notify();
    }

    pub fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_scanning = self.scan.is_some();
        self.folder.update(cx, |folder, cx| {
            if folder.is_disabled != is_scanning {
                folder.is_disabled = is_scanning;
                cx.notify();
            }
        });
        let config = self.engine.config();
        let pages = FirstPage::ALL.map(|page| {
            let title = match page {
                FirstPage::Albums => "Albums",
                FirstPage::Artists => "Artists",
                FirstPage::Tracks => "Tracks",
                FirstPage::ToFix => "To fix",
                FirstPage::Last => "Last page",
            };
            (page.name(), title, page == config.first_page)
        });
        let themes = config::Theme::ALL.map(|theme| {
            let title = match theme {
                config::Theme::System => "System",
                config::Theme::Light => "Light",
                config::Theme::Dark => "Dark",
            };
            (theme.name(), title, theme == config.theme)
        });
        let page = v_flex()
            .w_full()
            .max_w(px(880.))
            .px_7()
            .pb_6()
            .child(section("Library"))
            .child(setting(
                "Music folder",
                "Scanned for albums and tracks",
                div().w(px(380.)).child(self.folder.clone()),
                cx,
            ))
            .child(section("Window"))
            .child(setting(
                "Open on",
                "The page you see first",
                choices(
                    "first-page",
                    &pages,
                    |index| Change::FirstPage(FirstPage::ALL[index]),
                    cx,
                ),
                cx,
            ))
            .child(setting(
                "Colours",
                "Follows your desktop unless you choose",
                choices(
                    "theme",
                    &themes,
                    |index| Change::Theme(config::Theme::ALL[index]),
                    cx,
                ),
                cx,
            ));
        div()
            .id("settings-page")
            .test_support()
            .size_full()
            .child(page)
            .overflow_y_scrollbar()
            .into_any_element()
    }
}

/// Uses these colours from now on.
pub fn apply_theme(theme: config::Theme, window: &mut Window, cx: &mut App) {
    match theme {
        config::Theme::System => Theme::sync_system_appearance(Some(window), cx),
        config::Theme::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        config::Theme::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
    }
}

/// A few buttons of which one is active. Each has an ID, a title, and whether
/// it's the active one.
fn choices(
    id: &'static str,
    choices: &[(&'static str, &'static str, bool)],
    change: fn(usize) -> Change,
    cx: &mut Context<MainWindow>,
) -> impl IntoElement + use<> {
    let toggles = choices
        .iter()
        .map(|&(id, title, is_active)| Toggle::new(id).label(title).checked(is_active));
    ToggleGroup::new(id)
        .segmented()
        .outline()
        .single()
        .children(toggles)
        .on_click(cx.listener(move |this, checked: &Vec<bool>, window, cx| {
            // Clicking the current one unchecks it. Just stay there.
            if let Some(index) = checked.iter().position(|&checked| checked) {
                this.change_setting(&change(index), window, cx);
            }
            cx.notify();
        }))
}

fn section(title: &'static str) -> impl IntoElement {
    div().mt_6().text_lg().font_semibold().child(title)
}

fn setting(
    title: &'static str,
    description: &'static str,
    control: impl IntoElement,
    cx: &App,
) -> impl IntoElement {
    h_flex()
        .min_h(px(64.))
        .py_3()
        .gap_4()
        .justify_between()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            v_flex()
                .text_sm()
                .child(div().font_medium().child(title))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(description),
                ),
        )
        .child(control)
}
