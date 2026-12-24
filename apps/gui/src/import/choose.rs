//! The first step: which albums to import.

use std::ops::Range;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, ExternalPaths, SharedString, TestSupportExt, div, px, uniform_list,
};
use recension_engine::core::import::Question as Place;
use recension_engine::core::text::{count, printable};
use recension_engine::import::{Event, Question, Status};
use recension_engine::scan;

use super::{Step, Work};
use crate::main_window::MainWindow;
use crate::problems::badge;
use crate::rows::short_format;
use crate::sentence;

/// How many unreadable files to list.
const MOST_UNREADABLE: usize = 5;

impl MainWindow {
    pub(super) fn render_choose(&self, cx: &mut Context<Self>) -> AnyElement {
        let importing = &self.importing;
        let is_busy = self.is_busy();
        importing.folder.update(cx, |folder, cx| {
            if folder.is_disabled != is_busy {
                folder.is_disabled = is_busy;
                cx.notify();
            }
        });
        if let Some(work) = &importing.work {
            return self.render_import_reading(work, cx);
        }
        let has_import = importing.import.is_some();
        let theme = cx.theme();
        let (border, accent, muted) = (theme.border, theme.accent, theme.muted_foreground);
        let zone = v_flex()
            .flex_none()
            .mx_7()
            .mt_6()
            .px_6()
            .py(px(if has_import { 16. } else { 48. }))
            .gap_3()
            .items_center()
            .border_1()
            .border_dashed()
            .border_color(border)
            .rounded(px(8.))
            .drag_over::<ExternalPaths>(move |zone, _, _, _| zone.bg(accent))
            .child(div().text_lg().font_semibold().child("Drop folders here"))
            .child(
                div()
                    .w_full()
                    .max_w(px(520.))
                    .child(importing.folder.clone()),
            );
        let page = v_flex()
            .flex_1()
            .min_h_0()
            .children(self.render_unfinished(cx))
            .child(zone);
        let Some(import) = &importing.import else {
            let originals = if self.engine.config().trash_originals {
                "The original files go to the trash once their album is in the library."
            } else {
                "The original files stay where they are."
            };
            let text = format!("Nothing changes until you say so in the last step. {originals}");
            return page
                .child(div().mx_7().mt_4().text_sm().text_color(muted).child(text))
                .into_any_element();
        };
        let unreadable = import.unreadable.iter().take(MOST_UNREADABLE);
        let unreadable = unreadable.map(|file| {
            let path = file.path.display();
            let text = printable(&format!("Couldn't read {path}: {}", file.error));
            div().text_sm().text_color(cx.theme().danger).child(text)
        });
        let hidden = import.unreadable.len().saturating_sub(MOST_UNREADABLE);
        let rows = cx.processor(|this, range: Range<usize>, _, cx| {
            let rows = range.filter_map(|position| this.render_found_album(position, cx));
            rows.collect::<Vec<_>>()
        });
        let wanted = importing.wanted();
        let songs = wanted.iter().map(|&it| import.albums[it].songs.len());
        let status = format!(
            "{} of {}, {}",
            wanted.len(),
            count(import.albums.len(), "album"),
            count(songs.sum(), "song"),
        );
        let has_unknown = wanted.iter().any(|&position| {
            let album = &import.albums[position];
            !album.is_confirmed && album.matches.candidates.is_empty()
        });
        let next = Button::new("find-import")
            .label(if has_unknown {
                "Find releases"
            } else {
                "Continue"
            })
            .primary()
            .on_click(cx.listener(move |this, _, _, cx| {
                if has_unknown {
                    this.find_import_releases(cx);
                } else {
                    this.go_to_import_step(Step::Match, cx);
                }
            }));
        let reset = Button::new("reset-import")
            .label("Start over")
            .outline()
            .on_click(cx.listener(|this, _, _, cx| {
                this.importing.reset();
                cx.notify();
            }));
        let buttons = (!wanted.is_empty()).then_some(next);
        let buttons = [reset].into_iter().chain(buttons);
        page.child(
            v_flex()
                .flex_none()
                .px_7()
                .pt_5()
                .pb_2()
                .gap_1()
                .child(div().font_semibold().child("Albums in there"))
                .children(unreadable)
                .when(hidden > 0, |list| {
                    list.child(format!("and {}", count(hidden, "more unreadable file")))
                }),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list("found-albums", import.albums.len(), rows)
                        .track_scroll(&importing.found)
                        .size_full(),
                )
                .vertical_scrollbar(&importing.found),
        )
        .child(self.render_import_buttons(status, buttons, cx))
        .into_any_element()
    }

    fn render_found_album(&self, position: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let importing = &self.importing;
        let album = importing.import.as_ref()?.albums.get(position)?;
        let planned = &importing.plan.as_ref()?.albums[position];
        let is_known = |questions: &[Question]| {
            let mut questions = questions.iter();
            questions.any(|it| matches!(it, Question::Place(Place::Duplicate(_))))
        };
        let is_known =
            matches!(&planned.status, Status::Undecided(questions) if is_known(questions));
        let artist = album.files.artist.as_deref().unwrap_or("Unknown artist");
        let formats: Vec<_> = album
            .songs
            .iter()
            .map(|it| short_format(Some(&it.audio)))
            .collect();
        let format = match formats.first() {
            Some(first) if formats.iter().all(|it| it == first) => first,
            _ => "several formats",
        };
        let details = format!("{}, {format}", count(album.songs.len(), "song"));
        let muted = cx.theme().muted_foreground;
        let row = h_flex()
            .w_full()
            .h(px(52.))
            .px_7()
            .gap_4()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Checkbox::new(("import-this", position))
                    .checked(!album.is_skipped)
                    .accessibility_label(printable(&album.title()))
                    .on_click(cx.listener(move |this, is_checked: &bool, _, cx| {
                        if let Some(import) = &mut this.importing.import {
                            import.albums[position].is_skipped = !is_checked;
                        }
                        this.importing.update_plan();
                        cx.notify();
                    })),
            )
            .child(self.render_import_cover(position, px(36.), cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .child(
                        div()
                            .font_medium()
                            .truncate()
                            .child(printable(&format!("{} by {artist}", album.title()))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .truncate()
                            .child(printable(&album.folder.to_string_lossy())),
                    ),
            )
            .when(is_known, |row| {
                row.child(badge("Already in your library", cx))
            })
            .child(div().text_sm().text_color(muted).child(details));
        Some(row.into_any_element())
    }

    fn find_import_releases(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        if let Some(import) = &self.importing.import {
            let work = Work::Finding(import.find_releases(), None);
            self.start_import_work(work, cx);
        }
    }

    /// The page while it's reading files, or asking MusicBrainz.
    fn render_import_reading(&self, work: &Work, cx: &mut Context<Self>) -> AnyElement {
        let read = |what: &str, event: &scan::Event| match event {
            scan::Event::Listing { files } => {
                (format!("{what}: found {}", count(*files, "file")), None)
            }
            scan::Event::Reading { done, total, .. } => (
                format!("{what}: read {done} of {}", count(*total, "file")),
                Some((*done, *total)),
            ),
        };
        let (text, part) = match work {
            Work::Reading(_, Some(Event::Library(event))) => read("Your library", event),
            Work::Reading(_, Some(Event::Reading(event))) => read("New music", event),
            Work::Finding(_, Some(Event::LookingUp { done, total, title })) => (
                format!("Album {} of {total}: {}", done + 1, printable(title)),
                Some((*done, *total)),
            ),
            Work::Finishing(_) => ("Finishing the interrupted import".to_owned(), None),
            _ => ("Starting".to_owned(), None),
        };
        let note = matches!(work, Work::Finding(..)).then_some(
            "This asks MusicBrainz for releases, lrcmux for lyrics, and the Cover Art Archive \
             for covers. MusicBrainz is often busy, so it can take a while.",
        );
        let text = SharedString::from(text);
        let value = part.map(|(done, total)| done as f32 / total as f32 * 100.);
        v_flex()
            .px_7()
            .pt_6()
            .gap_4()
            .child(
                div()
                    .id("import-progress-text")
                    .test_support()
                    .aria_label(text.clone())
                    .font_medium()
                    .child(text),
            )
            .child(
                Bar::new("import-progress")
                    .loading(value.is_none())
                    .value(value.unwrap_or(0.)),
            )
            .children(note.map(|note| {
                let muted = cx.theme().muted_foreground;
                div().text_sm().text_color(muted).child(note)
            }))
            .child(h_flex().child(self.cancel_import_button("Cancel", cx)))
            .into_any_element()
    }

    pub(super) fn cancel_import_button(
        &self,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new("cancel-import")
            .label(label)
            .outline()
            .on_click(cx.listener(|this, _, _, _| match &this.importing.work {
                Some(Work::Reading(running, _)) => running.cancel(),
                Some(Work::Finding(running, _)) => running.cancel(),
                Some(Work::LookingUp(_, running)) => running.cancel(),
                Some(Work::Importing(running, _)) => running.cancel(),
                Some(Work::Finishing(running)) => running.cancel(),
                None => {}
            }))
    }

    /// Offers to finish an interrupted import.
    fn render_unfinished(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.importing.is_unfinished {
            return None;
        }
        let is_busy = self.is_busy();
        let page = v_flex()
            .id("unfinished-import")
            .test_support()
            .flex_none()
            .mx_7()
            .mt_6()
            .gap_3()
            .text_sm()
            .child(
                "The last import was interrupted while an album was on its way into the \
                 library. The next one finishes that first, or you can do it now.",
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("finish-import")
                            .label("Finish it now")
                            .primary()
                            .disabled(is_busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let running = this.engine.finish_import();
                                this.start_import_work(Work::Finishing(running), cx);
                            })),
                    )
                    .when(self.importing.cannot_finish, |buttons| {
                        buttons.child(
                            Button::new("give-up-import")
                                .label("Give up on that album")
                                .tooltip("Moves what's there already to the trash")
                                .outline()
                                .disabled(is_busy)
                                .on_click(cx.listener(|this, _, _, cx| this.give_up_import(cx))),
                        )
                    }),
            );
        Some(page.into_any_element())
    }

    fn give_up_import(&mut self, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let result = cx.background_spawn(async move { engine.give_up_import() });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            let _ = this.update(cx, |this, cx| {
                let error = result.err().map(|it| sentence(&it.to_string()).into());
                this.importing.cannot_finish = error.is_some();
                this.importing.error = error;
                this.start_scan(cx);
            });
        })
        .detach();
    }
}
