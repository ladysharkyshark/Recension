//! What there is before anyone has said where the music is.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window, div, px};
use recension_engine::Engine;
use recension_engine::config::{Change, Config, Folders};

use crate::folder::{Chosen, FolderField};
use crate::main_window::MainWindow;
use crate::sentence;

pub struct Welcome {
    folders: Folders,
    folder: Entity<FolderField>,
    /// Takes over once there's a folder.
    pub main: Option<Entity<MainWindow>>,
    _subscription: Subscription,
}

impl Welcome {
    pub fn new(folders: Folders, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let folder = cx.new(|cx| FolderField::new("folder", "~/Music".to_owned(), window, cx));
        let subscription = cx.subscribe_in(&folder, window, |this, _, event, window, cx| {
            // After picking one, it's better to look at it once more.
            if matches!(event, Chosen::Typed(_)) {
                this.start(window, cx);
            }
        });
        Self {
            folders,
            folder,
            main: None,
            _subscription: subscription,
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let change = Change::Library(self.folder.read(cx).path(cx));
        let file = self.folders.config_file();
        match Config::change(&file, &self.folders, &change).and_then(Engine::new) {
            Ok(engine) => {
                let folders = self.folders.clone();
                self.main = Some(cx.new(|cx| {
                    let mut main = MainWindow::new(engine, folders, window, cx);
                    main.start_scan(cx);
                    main
                }));
            }
            Err(error) => self.folder.update(cx, |folder, cx| {
                folder.error = Some(sentence(&error.to_string()).into());
                cx.notify();
            }),
        }
        cx.notify();
    }
}

impl Render for Welcome {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(main) = &self.main {
            return main.clone().into_any_element();
        }
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                v_flex()
                    .w(px(520.))
                    .child(
                        div()
                            .text_3xl()
                            .font_semibold()
                            .child("Where is your music?"),
                    )
                    .child(div().mt_3().text_color(cx.theme().muted_foreground).child(
                        "Recension reads this folder to list your albums. \
                                 It doesn’t change any files.",
                    ))
                    .child(
                        div()
                            .mt_5()
                            .mb_2()
                            .text_sm()
                            .font_medium()
                            .child("Music folder"),
                    )
                    .child(self.folder.clone())
                    .child(
                        h_flex().mt_5().child(
                            Button::new("start")
                                .label("Scan this folder")
                                .primary()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.start(window, cx);
                                })),
                        ),
                    ),
            )
            .into_any_element()
    }
}
