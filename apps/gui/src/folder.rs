//! A box for the path of a folder or a file, and a button to look for one.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Entity, EventEmitter, PathPromptOptions, SharedString, Subscription, TestSupportExt,
    Window, div,
};

pub struct FolderField {
    /// For the IDs of its parts.
    name: &'static str,
    /// Whether it's for a file instead.
    is_file: bool,
    input: Entity<InputState>,
    pub is_disabled: bool,
    /// What's wrong, for below the box.
    pub error: Option<SharedString>,
    _subscription: Subscription,
}

/// How the user chose it.
pub enum Chosen {
    /// With the enter key.
    Typed(PathBuf),
    /// In a dialog of the desktop.
    Picked(PathBuf),
}

impl EventEmitter<Chosen> for FolderField {}

impl FolderField {
    pub fn new(
        name: &'static str,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(path));
        let subscription = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                cx.emit(Chosen::Typed(this.path(cx)));
            }
        });
        Self {
            name,
            is_file: false,
            input,
            is_disabled: false,
            error: None,
            _subscription: subscription,
        }
    }

    /// The same for a file.
    pub fn for_file(name: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            is_file: true,
            ..Self::new(name, String::new(), window, cx)
        }
    }

    /// What's in the box right now.
    pub fn path(&self, cx: &gpui_kit::App) -> PathBuf {
        PathBuf::from(self.input.read(cx).value().trim())
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: self.is_file,
            directories: !self.is_file,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let paths = paths.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match paths {
                    Ok(Ok(Some(mut paths))) if !paths.is_empty() => {
                        let path = paths.swap_remove(0);
                        let text = path.to_string_lossy().into_owned();
                        this.input
                            .update(cx, |input, cx| input.set_value(text, window, cx));
                        this.error = None;
                        cx.emit(Chosen::Picked(path));
                    }
                    // This needs xdg-desktop-portal, which not everyone has.
                    Ok(Err(_)) => {
                        this.error = Some(
                            "Your desktop has no dialog for this, but you can type the path".into(),
                        );
                    }
                    // Closed without choosing anything.
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for FolderField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.name;
        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.input)
                                .id(self.name)
                                .disabled(self.is_disabled),
                        ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("choose-{}", self.name)))
                            .icon(IconName::Folder)
                            .label("Choose")
                            .outline()
                            .disabled(self.is_disabled)
                            .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))),
                    ),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .id(SharedString::from(format!("{}-error", name)))
                    .test_support()
                    .aria_label(error.clone())
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error)
            }))
    }
}
