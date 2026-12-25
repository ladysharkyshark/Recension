//! The second step: which release each album is.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, SharedString, Stateful, TestSupportExt, Window, div, px};
use recension_engine::core::text::printable;
use recension_engine::import::Question;
use recension_engine::matching::releases::pick::Verdict;

use super::{Step, Work};
use crate::main_window::MainWindow;
use crate::release::{edition_row, render_candidate, verdict};

/// How many releases are in sight at once.
const VISIBLE: usize = 3;

impl MainWindow {
    pub(super) fn render_match(&self, cx: &mut Context<Self>) -> AnyElement {
        let importing = &self.importing;
        let Some(album) = importing.current() else {
            return div().into_any_element();
        };
        let questions = album.questions();
        let is_open = questions
            .iter()
            .any(|it| matches!(it, Question::Release(_)));
        let candidates = &album.matches.candidates;
        let is_looking = matches!(importing.work, Some(Work::LookingUp(..)));
        let status: SharedString = if is_looking {
            "Asking MusicBrainz. It's often busy, so this can take a while.".into()
        } else if candidates.is_empty() {
            "Nothing found. Search with other words, paste a link, or keep its own tags.".into()
        } else if album.is_confirmed && album.release.is_none() {
            "It keeps its own tags, because that's what you chose".into()
        } else if album.is_confirmed {
            "Chosen by you".into()
        } else {
            verdict(album.matches.verdict, false).into()
        };
        let needs_attention = is_open || album.matches.verdict.needs_attention();
        let can_confirm = needs_attention && !album.is_confirmed && album.release.is_some();
        let mut unanswered = album.unanswered.iter().enumerate();
        let unanswered: Vec<_> = unanswered
            .by_ref()
            .map(|(index, text)| {
                let text = printable(text);
                div()
                    .id(("unanswered", index))
                    .test_support()
                    .aria_label(text.clone())
                    .text_color(cx.theme().warning)
                    .child(crate::sentence(&text))
            })
            .collect();
        let top = v_flex()
            .flex_none()
            .px_6()
            .py_4()
            .gap_3()
            .text_sm()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .id("match-status")
                            .test_support()
                            .aria_label(status.clone())
                            .flex_1()
                            .min_w_0()
                            .font_medium()
                            .child(status),
                    )
                    .when(can_confirm, |row| {
                        row.child(
                            Button::new("confirm-match")
                                .label("Yes, that's it")
                                .primary()
                                .disabled(importing.is_busy())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let release =
                                        this.importing.current().and_then(|album| album.release);
                                    this.pick_import_release(release, cx);
                                })),
                        )
                    }),
            )
            .children(unanswered)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&importing.text)
                                .id("import-text")
                                .cleanable(true),
                        ),
                    )
                    .child(
                        Button::new("look-up-import")
                            .label("Search")
                            .outline()
                            .disabled(importing.is_busy())
                            .on_click(cx.listener(|this, _, _, cx| this.look_up_import(cx))),
                    )
                    .child(
                        Button::new("keep-own-tags")
                            .label("Keep its own tags")
                            .outline()
                            .disabled(
                                importing.is_busy()
                                    || album.is_confirmed && album.release.is_none(),
                            )
                            .on_click(
                                cx.listener(|this, _, _, cx| this.pick_import_release(None, cx)),
                            ),
                    )
                    .child(
                        Button::new("skip-import")
                            .label("Leave it out")
                            .tooltip("Don't import this album")
                            .outline()
                            .disabled(importing.is_busy())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.change_import(|album| album.is_skipped = true, cx);
                                if this.importing.wanted().is_empty() {
                                    this.go_to_import_step(Step::Choose, cx);
                                }
                            })),
                    ),
            );
        let editions = (!candidates.is_empty()).then(|| {
            div()
                .flex_none()
                .w_full()
                .h(px(candidates.len().min(VISIBLE) as f32 * 77.))
                .border_b_1()
                .border_color(cx.theme().border)
                .child(importing.editions.render(
                    candidates.len(),
                    album.release,
                    |this, row, cx| this.pick_import_release(Some(row), cx),
                    Self::render_import_edition,
                    cx,
                ))
        });
        let details = album
            .candidate()
            .map(|candidate| render_candidate(&album.files, candidate, cx));
        let details = div()
            .flex_1()
            .min_h_0()
            .child(div().size_full().children(details).overflow_y_scrollbar());
        let next = Button::new("import-next")
            .label("Continue")
            .primary()
            .on_click(cx.listener(|this, _, _, cx| this.go_to_import_step(Step::Review, cx)));
        let buttons = [self.back_button(Step::Choose, cx), next];
        let wanted = importing.wanted();
        let import = importing.import.iter();
        let open = import.flat_map(|import| wanted.iter().map(|&it| &import.albums[it]));
        let open = open.filter(|album| super::match_status(album).1).count();
        let text = if open == 0 {
            "Every album has what it needs".to_owned()
        } else {
            format!("{open} of {} should get a look", wanted.len())
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.render_import_albums(cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(top)
                            .children(editions)
                            .child(details),
                    ),
            )
            .child(self.render_import_buttons(text, buttons, cx))
            .into_any_element()
    }

    fn render_import_edition(
        &self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(album) = self.importing.current() else {
            return div().id(("edition", row));
        };
        let release = &album.matches.candidates[row].release;
        let label = if album.is_confirmed && album.release == Some(row) {
            Some("Your choice")
        } else if album.files.release.as_ref() == Some(&release.id) {
            Some("In your files")
        } else if row == 0 && album.matches.verdict != Verdict::NoMatch {
            Some("Best match")
        } else {
            None
        };
        edition_row(row, release, label, cx)
    }

    /// Confirms which release the current album is, or that it's none of them.
    pub(super) fn pick_import_release(&mut self, release: Option<usize>, cx: &mut Context<Self>) {
        let importing = &mut self.importing;
        let position = importing.album;
        // Trying the next one stops the search for this one.
        let is_same =
            matches!(importing.work, Some(Work::LookingUp(album, _)) if album == position);
        if importing.is_busy() && !is_same {
            return;
        }
        let Some(import) = &mut importing.import else {
            return;
        };
        let album = &mut import.albums[position];
        let has_details = album.release == release && !is_same;
        album.choose(release);
        let details = (!has_details).then(|| import.details(position));
        if let Some(row) = release {
            importing.editions.show(row);
        }
        importing.update_plan();
        if let Some(details) = details {
            self.start_import_work(Work::LookingUp(position, details), cx);
        }
        cx.notify();
    }

    pub(super) fn look_up_import(&mut self, cx: &mut Context<Self>) {
        let text = self.importing.text.read(cx).value().trim().to_owned();
        if text.is_empty() || self.is_busy() {
            return;
        }
        if let Some(import) = &self.importing.import {
            let position = self.importing.album;
            let running = import.look_up(position, text);
            self.start_import_work(Work::LookingUp(position, running), cx);
        }
    }
}
