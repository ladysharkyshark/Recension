//! Parts of the window that keep what they drew.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, StyleRefinement, Subscription, WeakEntity, Window, div,
};

use crate::main_window::MainWindow;

type Draw = fn(&mut MainWindow, &mut Window, &mut Context<MainWindow>) -> AnyElement;

/// A part of the window. It's only drawn again when something in the window
/// changes, and not when another part scrolls.
pub struct Part {
    main: WeakEntity<MainWindow>,
    draw: Draw,
    _subscription: Subscription,
}

impl Part {
    pub fn new(draw: Draw, cx: &mut Context<MainWindow>) -> Entity<Self> {
        let main = cx.entity();
        cx.new(|cx| Self {
            main: main.downgrade(),
            draw,
            _subscription: cx.observe(&main, |_, _, cx| cx.notify()),
        })
    }

    /// Draws it with a size that doesn't depend on what's in it.
    pub fn show(
        part: &Entity<Self>,
        size: impl FnOnce(StyleRefinement) -> StyleRefinement,
        window: &Window,
    ) -> AnyElement {
        let size = size(StyleRefinement::default());
        // Screen readers only get what was drawn for this frame.
        if window.is_a11y_active() {
            let mut area = div();
            *area.style() = size;
            return area.child(part.clone()).into_any_element();
        }
        part.clone().cached(size).into_any_element()
    }
}

impl Render for Part {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draw = self.draw;
        let main = self.main.update(cx, |main, cx| draw(main, window, cx));
        main.unwrap_or_else(|_| div().into_any_element())
    }
}
