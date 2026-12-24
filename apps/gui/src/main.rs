//! Recension in a window.
//!
//! This only shows things and passes clicks on. The engine does everything else.
#![forbid(unsafe_code)]

use gpui_kit::component::{ActiveTheme, Theme, ThemeMode, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, KeyBinding, SharedString, Window, WindowBounds, WindowOptions, actions,
    px, size,
};
use recension_engine::config::{self, Config, Folders};
use recension_engine::{Engine, Error};

mod artists;
mod covers;
mod info;
mod list;
mod main_window;
#[cfg(feature = "measure")]
mod measure;
mod problems;
mod rows;
mod shelf;
mod sidebar;
#[cfg(test)]
mod tests;
mod to_fix;

use main_window::MainWindow;

actions!(
    recension,
    [
        /// Closes the app.
        Quit,
        /// Looks for new and changed files.
        Scan,
        /// Goes to the search box.
        Search,
    ]
);

fn main() {
    let engine = load_engine();
    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    app.run(move |cx| {
        init(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        match engine {
            Ok(engine) => open(engine.config().theme, cx, |window, cx| {
                cx.new(|cx| {
                    #[cfg(feature = "measure")]
                    measure::start(window, cx);
                    MainWindow::new(engine, window, cx)
                })
            }),
            Err(error) => open(config::Theme::System, cx, move |_, cx| {
                cx.new(|_| Failure(error.to_string().into()))
            }),
        }
    });
}

fn load_engine() -> Result<Engine, Error> {
    let folders = Folders::from_env()?;
    Engine::new(Config::load(&folders.config_file(), &folders)?)
}

fn init(cx: &mut App) {
    gpui_kit::init(cx);
    cx.bind_keys([
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-f", Search, None),
        KeyBinding::new("f5", Scan, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
}

fn open<V: Render>(
    theme: config::Theme,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> gpui_kit::Entity<V> + 'static,
) {
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(900.), px(500.))),
        app_id: Some("recension".to_owned()),
        titlebar: Some(gpui_kit::TitlebarOptions {
            title: Some("Recension".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        match theme {
            config::Theme::Light => Theme::change(ThemeMode::Light, Some(window), cx),
            config::Theme::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
            config::Theme::System => {
                Theme::sync_system_appearance(Some(window), cx);
                window
                    .observe_window_appearance(|window, cx| {
                        Theme::sync_system_appearance(Some(window), cx);
                    })
                    .detach();
            }
        }
        build(window, cx)
    })
    .detach_and_log_err(cx);
}

/// All there is to see if the settings are unusable.
struct Failure(SharedString);

impl Render for Failure {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p_8()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.0.clone())
    }
}
