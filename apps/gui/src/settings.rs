//! The page with the settings.

use gpui_kit::component::button::{Toggle, ToggleGroup, ToggleVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, StyledExt, Theme, ThemeMode, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, TestSupportExt, Window, div, px};
use recension_engine::Engine;
use recension_engine::config::{self, Change, Config, FirstPage};

use crate::convert::Convert;
use crate::lossy::Lossy;
use crate::main_window::MainWindow;
use crate::sentence;

/// Some bitrates to choose from, with an ID and a title. The settings file can have
/// any other.
const BITRATES: [(u16, &str, &str); 5] = [
    (64, "kbit-64", "64"),
    (96, "kbit-96", "96"),
    (128, "kbit-128", "128"),
    (160, "kbit-160", "160"),
    (192, "kbit-192", "192"),
];

impl MainWindow {
    /// Whether something is using the folders or changing the index.
    pub const fn is_busy(&self) -> bool {
        self.scan.is_some()
            || self.lossy.is_busy()
            || self.convert.is_busy()
            || self.releases.finding.is_some()
            || self.importing.is_busy()
            || self.editing.is_busy()
    }

    pub fn change_setting(&mut self, change: &Change, window: &mut Window, cx: &mut Context<Self>) {
        let field = match change {
            Change::Library(_) => Some(&self.folder),
            Change::LossyCopy(_) => Some(&self.lossy_folder),
            _ => None,
        };
        let field = field.cloned();
        // The settings page doesn't offer this, but the other one might.
        if field.is_some() && self.is_busy() {
            return;
        }
        let file = self.folders.config_file();
        let result = Config::change(&file, &self.folders, change).and_then(Engine::new);
        let error = match result {
            Ok(engine) => {
                let is_elsewhere = engine.config().library != self.engine.config().library;
                self.engine = engine;
                // A plan is only right for the settings it was made with.
                let changes_plan = field.is_some() || matches!(change, Change::LossyBitrate(_));
                if changes_plan && !self.lossy.is_busy() {
                    self.lossy = Lossy::default();
                }
                apply_theme(self.engine.config().theme, window, cx);
                if is_elsewhere {
                    self.importing.reset();
                    self.convert = Convert::default();
                    self.editing.reset();
                    self.start_scan(cx);
                }
                self.update_import_settings();
                None
            }
            Err(error) => Some(sentence(&error.to_string()).into()),
        };
        if let Some(field) = field {
            field.update(cx, |folder, cx| {
                folder.error = error;
                cx.notify();
            });
        } else if let Some(text) = error {
            self.show_error(text);
        }
        cx.notify();
    }

    pub fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_busy = self.is_busy();
        for field in [&self.folder, &self.lossy_folder] {
            field.update(cx, |folder, cx| {
                if folder.is_disabled != is_busy {
                    folder.is_disabled = is_busy;
                    cx.notify();
                }
            });
        }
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
        let bitrates =
            BITRATES.map(|(bitrate, id, title)| (id, title, bitrate == config.lossy_bitrate));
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
            .child(section("MusicBrainz"))
            .child(setting(
                "Preferred countries",
                "Two-letter codes. XW is worldwide. They decide if several releases fit equally well",
                div().w(px(160.)).child(self.render_countries()),
                cx,
            ))
            .child(section("Import"))
            .child(setting(
                "Names",
                "Parts in {} are left out if they'd be empty",
                div().w(px(460.)).child(self.render_template()),
                cx,
            ))
            .child(setting(
                "Original files",
                "What happens to them once their album is in the library",
                choices(
                    "trash-originals",
                    &[
                        ("keep-originals", "Stay", !config.trash_originals),
                        ("trash-them", "Go to the trash", config.trash_originals),
                    ],
                    |index| Change::TrashOriginals(index == 1),
                    cx,
                ),
                cx,
            ))
            .child(section("Lossy copy"))
            .child(setting(
                "Folder",
                "Only for the copy. Anything else in there goes to the trash",
                div().w(px(380.)).child(self.lossy_folder.clone()),
                cx,
            ))
            .child(setting(
                "Bitrate",
                "In kbit/s. A new one means encoding every song again",
                choices(
                    "lossy-bitrate",
                    &bitrates,
                    |index| Change::LossyBitrate(BITRATES[index].0),
                    cx,
                ),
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
