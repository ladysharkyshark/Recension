//! Shows where a script clicks, so that people can follow a recording.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, MouseDownEvent, div, px, rgba};

use crate::main_window::MainWindow;

const SIZE: f32 = 36.;

impl MainWindow {
    /// Adds a circle that stays for a moment after each click.
    pub fn show_clicks(&self, view: Div, cx: &mut Context<Self>) -> Div {
        view.relative()
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.clicked = Some(event.position);
                cx.notify();
                let position = event.position;
                cx.spawn(async move |this, cx| {
                    let shown = Duration::from_millis(700);
                    cx.background_executor().timer(shown).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.clicked == Some(position) {
                            this.clicked = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }))
            .children(self.clicked.map(|position| {
                div()
                    .absolute()
                    .left(position.x - px(SIZE / 2.))
                    .top(position.y - px(SIZE / 2.))
                    .size(px(SIZE))
                    .rounded_full()
                    .border_2()
                    .border_color(rgba(0xff30_60ff))
                    .bg(rgba(0xff30_6050))
            }))
    }
}
