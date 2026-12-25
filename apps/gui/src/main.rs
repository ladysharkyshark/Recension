//! Recension in a window.
//!
//! This only shows things and passes clicks on. The engine does everything else.
#![deny(unsafe_code)] // Only `return_large_buffers` may, to change a setting of the allocator.

use gpui_kit::component::{ActiveTheme, Theme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, KeyBinding, SharedString, Window, WindowBounds, WindowOptions, actions,
    px,
};
use recension_engine::config::{self, Config, Folders};
use recension_engine::{Engine, Error};

mod artists;
#[cfg(feature = "driver")]
mod clicks;
mod convert;
mod covers;
mod edit;
mod folder;
mod import;
mod info;
mod lines;
mod list;
mod lossy;
mod main_window;
#[cfg(feature = "measure")]
mod measure;
mod part;
mod problems;
mod release;
mod rows;
mod settings;
mod shelf;
mod sidebar;
#[cfg(test)]
mod tests;
mod to_fix;
mod welcome;

use main_window::MainWindow;
use welcome::Welcome;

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
    #[cfg(target_env = "gnu")]
    return_large_buffers();
    let folders = Folders::from_env();
    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    app.run(move |cx| {
        init(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let folders = match folders {
            Ok(folders) => folders,
            Err(error) => return show_failure(error, cx),
        };
        let config = Config::load(&folders.config_file(), &folders);
        match config.map_err(Error::from).and_then(Engine::new) {
            Ok(engine) => open(cx, |window, cx| {
                cx.new(|cx| {
                    #[cfg(feature = "measure")]
                    measure::start(window, cx);
                    MainWindow::new(engine, folders, window, cx)
                })
            }),
            Err(Error::Config(config::Error::NoLibrary(_))) => open(cx, |window, cx| {
                cx.new(|cx| Welcome::new(folders, window, cx))
            }),
            Err(error) => show_failure(error, cx),
        }
    });
}

fn show_failure(error: impl std::fmt::Display, cx: &mut App) {
    let text = error.to_string().into();
    open(cx, move |_, cx| cx.new(|_| Failure(text)));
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

/// Gives memory for large pictures back to the system right after using it.
///
/// glibc only does that until the first one is freed. Then it starts to keep
/// them, separately for each background thread, which was 180 MB with 16
/// threads after making a few hundred small covers.
#[cfg(target_env = "gnu")]
fn return_large_buffers() {
    #[allow(unsafe_code)] // The only place in the crate.
    // SAFETY: This only sets a number, before there are other threads. If it
    // fails, the app just uses more memory.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 << 10);
    }
}

fn open<V: Render>(
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> gpui_kit::Entity<V> + 'static,
) {
    let size = gpui_kit::size(px(1280.), px(800.));
    // The whole screen, because that's the most work.
    #[cfg(feature = "measure")]
    let size = cx.primary_display().map_or(size, |it| it.bounds().size);
    let bounds = Bounds::centered(None, size, cx);
    let window_bounds = match cfg!(feature = "measure") {
        true => WindowBounds::Fullscreen(bounds),
        false => WindowBounds::Windowed(bounds),
    };
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        window_min_size: Some(gpui_kit::size(px(900.), px(500.))),
        app_id: Some("recension".to_owned()),
        titlebar: Some(gpui_kit::TitlebarOptions {
            title: Some("Recension".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        Theme::sync_system_appearance(Some(window), cx);
        build(window, cx)
    })
    .detach_and_log_err(cx);
}

/// Starts with a capital letter. The engine's texts are for the middle of a
/// sentence.
fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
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
