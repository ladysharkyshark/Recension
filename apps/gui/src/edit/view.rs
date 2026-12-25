//! What the page looks like.

use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, ElementId, SharedString, Stateful, TestSupportExt, Window, div, px,
};
use recension_engine::core::lyrics::has_timestamps;
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::tags::{Entry, Key, Tags};
use recension_engine::core::text::{count, printable};
use recension_engine::edit::{Album, Change, Planned};
use recension_engine::import::{CoverOrigin, Event};
use recension_engine::scan;

use super::{Target, Work};
use crate::covers;
use crate::main_window::MainWindow;
use crate::problems::badge;
use crate::release::{edition_row, heading, render_candidate, render_change, verdict};
use crate::sentence;

/// How many releases are in sight at once.
const VISIBLE: usize = 3;

const DIFFERENT: &str = "Different for each song";

impl MainWindow {
    pub fn render_edit(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let editing = &self.editing;
        let error = editing.error.clone().map(|error| {
            div()
                .id("edit-error")
                .test_support()
                .aria_label(error.clone())
                .flex_none()
                .px_6()
                .py_3()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(error)
        });
        let page = v_flex()
            .id("edit-page")
            .test_support()
            .size_full()
            .children(error);
        let is_working = matches!(
            editing.work,
            Some(Work::Opening(..) | Work::Writing(..) | Work::Undoing(_))
        );
        let (Some(edit), Some(album), Some(planned), false) = (
            &editing.edit,
            editing.current(),
            editing.plan.get(editing.album),
            is_working,
        ) else {
            return page.child(self.render_edit_work(cx)).into_any_element();
        };
        let albums = (edit.albums.len() > 1).then(|| {
            editing.albums.render(
                edit.albums.len(),
                Some(editing.album),
                Self::go_to_edit_album,
                Self::render_edit_row,
                cx,
            )
        });
        let has_question = album.open_question().is_some();
        let releases = has_question || editing.shows_releases && album.wants_release;
        let tags = self.render_changed_tags(album, planned, cx);
        let (first, second) = if editing.is_by_hand {
            (Some(self.render_all_tags(album, cx)), Some(tags))
        } else {
            (Some(tags), None)
        };
        let content = v_flex()
            .p_6()
            .gap_1()
            .text_sm()
            .child(self.render_edit_top(album, window, cx))
            .when(releases, |page| page.child(self.render_releases(album, cx)))
            .when(self.shows(album, ProblemKind::Cover), |page| {
                page.child(self.render_edit_cover(album, cx))
            })
            .when(self.shows(album, ProblemKind::Lyrics), |page| {
                page.child(self.render_edit_lyrics(album, cx))
            })
            .children(first)
            .children(second)
            .child(render_files(planned, cx));
        page.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_start()
                .children(albums)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(div().size_full().child(content).overflow_y_scrollbar()),
                ),
        )
        .child(self.render_edit_buttons(cx))
        .into_any_element()
    }

    /// Whether to show the part for the lyrics or the cover.
    fn shows(&self, album: &Album, kind: ProblemKind) -> bool {
        self.editing.is_by_hand || album.fixes.contains(&kind)
    }

    /// The page while it's reading, asking or writing, or after that didn't work.
    fn render_edit_work(&self, cx: &mut Context<Self>) -> AnyElement {
        let (text, part) = match &self.editing.work {
            None => (String::new(), None),
            Some(Work::Opening(_, Some(Event::LookingUp { done, total, title }))) => (
                format!("Album {} of {total}: {}", done + 1, printable(title)),
                Some((*done, *total)),
            ),
            Some(Work::Opening(
                _,
                Some(Event::Library(scan::Event::Reading { done, total, .. })),
            )) => {
                let total_files = count(*total, "file");
                (
                    format!("Read {done} of {total_files}"),
                    Some((*done, *total)),
                )
            }
            Some(Work::Writing(_, progress)) if progress.total > 0 => (
                format!(
                    "{} of {} ready",
                    progress.done,
                    count(progress.total, "song")
                ),
                Some((progress.done, progress.total)),
            ),
            Some(Work::Undoing(_)) => ("Undoing".to_owned(), None),
            Some(_) => ("Starting".to_owned(), None),
        };
        let text = SharedString::from(text);
        let is_working = self.editing.is_busy();
        let is_asking =
            matches!(self.editing.work, Some(Work::Opening(..))) && !self.editing.is_by_hand;
        let note = is_asking.then_some(
            "This asks MusicBrainz for releases, lrcmux for lyrics, and the Cover Art Archive \
             for covers, but only for what's missing. MusicBrainz is often busy, so it can take \
             a while. Nothing changes before you say so.",
        );
        let value = part.map(|(done, total)| done as f32 / total as f32 * 100.);
        v_flex()
            .px_6()
            .pt_6()
            .gap_4()
            .when(is_working, |page| {
                page.child(
                    div()
                        .id("edit-progress-text")
                        .test_support()
                        .aria_label(text.clone())
                        .font_medium()
                        .child(text),
                )
                .child(
                    Bar::new("edit-progress")
                        .loading(value.is_none())
                        .value(value.unwrap_or(0.)),
                )
            })
            .children(note.map(|note| {
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(note)
            }))
            .child(
                h_flex().child(
                    Button::new("cancel-edit")
                        .label(if is_working { "Stop" } else { "Go back" })
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_edit(cx))),
                ),
            )
            .into_any_element()
    }

    /// One line in the list of albums.
    fn render_edit_row(
        &self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let element = div().id(("edit-album", row));
        let editing = &self.editing;
        let (Some(edit), Some(planned)) = (&editing.edit, editing.plan.get(row)) else {
            return element;
        };
        let album = &edit.albums[row];
        let title = printable(&album.found.title());
        let (status, needs_attention) = if editing.skipped.contains(&row) {
            ("Left out", false)
        } else if album.open_question().is_some() {
            ("Which release?", true)
        } else if planned.is_empty() {
            ("Nothing changes", false)
        } else if album.wants_release
            && !album.found.is_confirmed
            && album.found.matches.verdict.needs_attention()
        {
            ("Check the release", true)
        } else {
            ("Ready", false)
        };
        let cover = editing.positions.get(row).copied().flatten();
        let cover = cover.map(|it| covers::render(&self.covers, it, px(40.), window, cx));
        let muted = cx.theme().muted_foreground;
        element
            .aria_label(format!("{title}, {status}"))
            .flex()
            .items_center()
            .h(px(60.))
            .px_3()
            .gap_3()
            .children(cover)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_medium().truncate().child(title))
                    .child(h_flex().child(if needs_attention {
                        badge(status, cx)
                    } else {
                        let status = div().text_xs().text_color(muted).child(status);
                        status.into_any_element()
                    })),
            )
    }

    fn render_edit_top(
        &self,
        album: &Album,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let editing = &self.editing;
        let size = px(140.);
        let position = editing.positions.get(editing.album).copied().flatten();
        let cover = match (&editing.picture, position) {
            (Some((_, picture)), _) => Some(covers::draw(picture, size, cx)),
            (None, Some(it)) => Some(covers::render(&self.covers, it, size, window, cx)),
            (None, None) => None,
        };
        let found = &album.found;
        let artist = found.files.artist.as_deref().unwrap_or("Unknown artist");
        let muted = cx.theme().muted_foreground;
        let release = album.wants_release.then(|| {
            let details = found.candidate().map_or_else(
                || "Keeps its own tags".to_owned(),
                |it| printable(&it.release.details()),
            );
            let why = if found.is_confirmed {
                "Chosen by you".to_owned()
            } else {
                verdict(found.matches.verdict, false)
            };
            v_flex()
                .mt_2()
                .child(
                    div()
                        .id("edit-release")
                        .test_support()
                        .aria_label(details.clone())
                        .child(details),
                )
                .child(
                    div()
                        .id("edit-verdict")
                        .test_support()
                        .aria_label(why.clone())
                        .text_color(muted)
                        .child(why),
                )
        });
        let is_skipped = editing.skipped.contains(&editing.album);
        let is_one_of_many = editing.plan.len() > 1;
        let buttons = h_flex()
            .mt_3()
            .gap_2()
            .flex_wrap()
            .when(
                album.wants_release && album.open_question().is_none(),
                |row| {
                    row.child(
                        Button::new("show-releases")
                            .label(if editing.shows_releases {
                                "Hide the releases"
                            } else {
                                "Change the release"
                            })
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editing.shows_releases ^= true;
                                cx.notify();
                            })),
                    )
                },
            )
            .when(!editing.is_by_hand, |row| {
                row.child(
                    Button::new("edit-by-hand")
                        .label("Edit by hand")
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.editing.is_by_hand = true;
                            cx.notify();
                        })),
                )
            })
            .when(is_one_of_many, |row| {
                row.child(
                    Button::new("skip-edit")
                        .label(if is_skipped {
                            "Don't leave it out"
                        } else {
                            "Leave it out"
                        })
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| this.skip_edit_album(cx))),
                )
            });
        h_flex().items_start().gap_5().children(cover).child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_2xl()
                        .line_height(px(32.))
                        .font_semibold()
                        .child(printable(&found.title())),
                )
                .child(printable(artist))
                .children(release)
                .child(buttons),
        )
    }

    /// Lets someone choose the release.
    fn render_releases(&self, album: &Album, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let editing = &self.editing;
        let is_busy = editing.is_busy();
        let found = &album.found;
        let candidates = &found.matches.candidates;
        let text = if is_busy {
            "Asking MusicBrainz. It's often busy, so this can take a while."
        } else if candidates.is_empty() {
            "Nothing found. Search with other words, paste a link, or keep its own tags."
        } else if album.open_question().is_some() {
            "Which release is it? Its tags aren't used before you decide."
        } else {
            "Which release is it?"
        };
        let can_confirm = !found.is_confirmed && found.release.is_some();
        let search = h_flex()
            .gap_2()
            .when(can_confirm, |row| {
                row.child(
                    Button::new("confirm-edit")
                        .label("Yes, that's it")
                        .primary()
                        .disabled(is_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let album = this.editing.current();
                            let release = album.and_then(|album| album.found.release);
                            this.pick_edit_release(release, cx);
                        })),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&editing.text).id("edit-text").cleanable(true)),
            )
            .child(
                Button::new("look-up-edit")
                    .label("Search")
                    .outline()
                    .disabled(is_busy)
                    .on_click(cx.listener(|this, _, _, cx| this.look_up_edit(cx))),
            )
            .child(
                Button::new("keep-own")
                    .label("Keep its own tags")
                    .outline()
                    .disabled(is_busy || found.is_confirmed && found.release.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.pick_edit_release(None, cx))),
            );
        let editions = (!candidates.is_empty()).then(|| {
            div()
                .w_full()
                .h(px(candidates.len().min(VISIBLE) as f32 * 77.))
                .border_1()
                .border_color(cx.theme().border)
                .child(editing.editions.render(
                    candidates.len(),
                    found.release,
                    |this, row, cx| this.pick_edit_release(Some(row), cx),
                    Self::render_edit_edition,
                    cx,
                ))
        });
        // Otherwise the tags are already on the page.
        let candidate = album
            .open_question()
            .and_then(|_| found.candidate())
            .map(|candidate| render_candidate(&found.files, candidate, cx));
        v_flex()
            .mt_5()
            .gap_3()
            .child(
                div()
                    .id("edit-question")
                    .test_support()
                    .aria_label(text)
                    .font_semibold()
                    .child(text),
            )
            .child(search)
            .children(editions)
            .children(candidate)
    }

    fn render_edit_edition(
        &self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(album) = self.editing.current() else {
            return div().id(("edition", row));
        };
        let found = &album.found;
        let release = &found.matches.candidates[row].release;
        let label = if found.is_confirmed && found.release == Some(row) {
            Some("Your choice")
        } else if found.files.release.as_ref() == Some(&release.id) {
            Some("In your files")
        } else {
            None
        };
        edition_row(row, release, label, cx)
    }

    fn render_edit_cover(&self, album: &Album, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let text = match album.cover.as_ref().map(|cover| &cover.origin) {
            Some(CoverOrigin::File(file, _)) => {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                printable(&format!("New cover from {name}"))
            }
            Some(CoverOrigin::Song(_)) => "New cover from inside of the songs".to_owned(),
            Some(CoverOrigin::Release) => "New cover from the Cover Art Archive".to_owned(),
            Some(CoverOrigin::OtherEdition) => {
                "New cover from the Cover Art Archive, for another edition".to_owned()
            }
            None => "Stays the same".to_owned(),
        };
        v_flex()
            .child(heading("Cover"))
            .child(
                h_flex()
                    .min_h(px(32.))
                    .gap_3()
                    .child(
                        div()
                            .id("edit-cover")
                            .test_support()
                            .aria_label(text.clone())
                            .child(text),
                    )
                    .when(album.cover.is_some(), |row| {
                        row.child(
                            Button::new("keep-cover")
                                .label("Don't change it")
                                .ghost()
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.change_edit(|album| album.cover = None, cx);
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(div().flex_none().child("Use a picture"))
                    .child(
                        div()
                            .flex_1()
                            .max_w(px(520.))
                            .child(self.editing.cover_file.clone()),
                    ),
            )
    }

    fn render_edit_lyrics(
        &self,
        album: &Album,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let songs = album.found.songs.iter().enumerate().map(|(index, song)| {
            let editor = (self.editing.target == Some(Target::Lyrics(index))).then(|| {
                self.render_typing(
                    format!("Lyrics of {}", song_title(album, index)),
                    "With timestamps like [00:12.34], players can follow them.",
                    cx,
                )
            });
            let new = album.lyrics.get(&index);
            let old = song.lyrics.text().filter(|text| !text.is_empty());
            let status = match (new.map(String::as_str), old) {
                (Some(""), _) => "Removed",
                (Some(text), _) if has_timestamps(text) => "New, with timestamps",
                (Some(_), _) => "New, without timestamps",
                (None, Some(text)) if has_timestamps(text) => "With timestamps",
                (None, Some(_)) => "Without timestamps",
                (None, None) => "No lyrics",
            };
            let id = |what: &str| ElementId::Name(format!("{what}-lyrics-{index}").into());
            let is_new = new.is_some();
            let row = row(id("song"), status, cx)
                .child(div().flex_1().min_w_0().truncate().child(format!(
                    "{}. {}",
                    index + 1,
                    song_title(album, index)
                )))
                .child(
                    div()
                        .flex_none()
                        .text_color(cx.theme().muted_foreground)
                        .child(status),
                )
                .child(
                    Button::new(id("edit"))
                        .label("Edit")
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_typing(Target::Lyrics(index), window, cx);
                        })),
                )
                .when(is_new || old.is_some(), |row| {
                    row.child(
                        Button::new(id("remove"))
                            .label(if is_new {
                                "Don't change them"
                            } else {
                                "Remove"
                            })
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let change = |album: &mut Album| {
                                    if album.lyrics.remove(&index).is_none() {
                                        album.lyrics.insert(index, String::new());
                                    }
                                };
                                this.change_edit(change, cx);
                            })),
                    )
                });
            v_flex().child(row).children(editor)
        });
        v_flex().child(heading("Lyrics")).children(songs)
    }

    /// The box for values or lyrics.
    fn render_typing(
        &self,
        title: String,
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editing = &self.editing;
        let is_lyrics = matches!(editing.target, Some(Target::Lyrics(_)));
        let name = (editing.target == Some(Target::NewTag))
            .then(|| Input::new(&editing.name).id("tag-name"));
        v_flex()
            .my_2()
            .p_4()
            .gap_3()
            .rounded(px(8.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .child(div().font_semibold().child(title))
            .children(name)
            .child(
                div()
                    .id("values")
                    .test_support()
                    .child(Textarea::new(&editing.values)),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(hint))
            .when(is_lyrics, |page| {
                page.child(
                    h_flex()
                        .gap_3()
                        .child(div().flex_none().child("Read a file"))
                        .child(
                            div()
                                .flex_1()
                                .max_w(px(520.))
                                .child(editing.lyrics_file.clone()),
                        ),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("finish-typing")
                            .label("Use this")
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| this.finish_typing(cx))),
                    )
                    .child(
                        Button::new("stop-typing")
                            .label("Never mind")
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editing.target = None;
                                this.editing.error = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    /// Every tag of all songs, or of one.
    fn render_all_tags(&self, album: &Album, cx: &mut Context<Self>) -> AnyElement {
        let editing = &self.editing;
        let hint = "One value per line.";
        let which = editing
            .song
            .map_or_else(|| "all songs".to_owned(), |song| song_title(album, song));
        let new_tag = (editing.target == Some(Target::NewTag))
            .then(|| self.render_typing(format!("New tag for {which}"), hint, cx));
        let songs = editing.songs().into_iter();
        let songs: Vec<_> = songs.map(|song| album.tags(song)).collect();
        let mut names: Vec<String> = Vec::new();
        for tags in &songs {
            for entry in tags.entries() {
                if let Entry::Field { name, .. } = entry {
                    let name = name.to_ascii_uppercase();
                    if !Key::Lyrics.names().contains(&&*name) && !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
        }
        let rows = names.into_iter().map(|name| {
            let value = shared_values(&songs, &name);
            let value = value.map_or_else(|| DIFFERENT.to_owned(), |it| printable(&it.join("; ")));
            let id = |what: &str| ElementId::Name(format!("{what}-{name}").into());
            let is_open = matches!(&editing.target, Some(Target::Tag(open)) if *open == name);
            let editor = is_open
                .then(|| self.render_typing(format!("{} of {which}", printable(&name)), hint, cx));
            let to_edit = name.clone();
            let row = row(id("value"), value.clone(), cx)
                .child(
                    div()
                        .w(px(200.))
                        .flex_none()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(printable(&name)),
                )
                .child(div().flex_1().min_w_0().truncate().child(value))
                .child(
                    Button::new(id("edit"))
                        .label("Edit")
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_typing(Target::Tag(to_edit.clone()), window, cx);
                        })),
                )
                .child(
                    Button::new(id("remove"))
                        .label("Remove")
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let songs = this.editing.songs();
                            // The name comes from a file, so it's fine.
                            let change = |album: &mut Album| drop(album.set_tag(songs, &name, &[]));
                            this.change_edit(change, cx);
                        })),
                );
            v_flex().child(row).children(editor)
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .child(
                h_flex()
                    .mt_5()
                    .mb_1()
                    .gap_3()
                    .child(div().font_semibold().child("Tags of"))
                    .child(self.render_song_choice(album, &which, cx))
                    .child(div().flex_1())
                    .child(
                        Button::new("new-tag")
                            .label("Add a tag")
                            .outline()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_typing(Target::NewTag, window, cx);
                            })),
                    ),
            )
            .children(new_tag)
            .children(rows)
            .into_any_element()
    }

    fn render_song_choice(
        &self,
        album: &Album,
        current: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.entity();
        let chosen = self.editing.song;
        let songs = 0..album.found.songs.len();
        let songs = songs.map(|song| {
            let title = format!("{}. {}", song + 1, song_title(album, song));
            (Some(song), title)
        });
        let choices: Vec<_> = [(None, "All songs".to_owned())]
            .into_iter()
            .chain(songs)
            .collect();
        Button::new("edit-song")
            .label(sentence(current))
            .outline()
            .small()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, window, _| {
                let choices = choices.iter().cloned();
                choices.fold(menu.scrollable(true), |menu, (song, title)| {
                    menu.item(PopupMenuItem::new(title).checked(song == chosen).on_click(
                        window.listener_for(&view, move |this: &mut Self, _, _, cx| {
                            this.editing.song = song;
                            this.editing.target = None;
                            cx.notify();
                        }),
                    ))
                })
            })
    }

    /// The tags that would change.
    fn render_changed_tags(
        &self,
        album: &Album,
        planned: &Planned,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shows_new = self.editing.shows_new_tags;
        // What someone typed is no surprise, but it should be in sight.
        let is_new = |change: &&Change| change.now.is_empty() && !change.is_typed;
        let new = planned.shared.iter().filter(is_new).count()
            + planned.songs.iter().flatten().filter(is_new).count();
        let is_shown = |change: &&Change| shows_new || !is_new(change);
        let all: Vec<_> = (0..album.found.songs.len()).collect();
        let shared = planned.shared.iter().filter(is_shown);
        let shared: Vec<_> = shared
            .map(|it| self.render_edit_tag(it, &all, None, cx))
            .collect();
        let mut page = v_flex()
            .child(heading("Tags that change"))
            .when(planned.retagged.is_empty(), |page| {
                let muted = cx.theme().muted_foreground;
                page.child(div().text_color(muted).child("None"))
            })
            .children(shared);
        for (song, changes) in planned.songs.iter().enumerate() {
            let changes: Vec<_> = changes.iter().filter(is_shown).collect();
            if changes.is_empty() {
                continue;
            }
            let title = format!("{}. {}", song + 1, song_title(album, song));
            page = page.child(div().mt_4().mb_1().font_medium().child(title));
            for change in changes {
                page = page.child(self.render_edit_tag(change, &[song], Some(song), cx));
            }
        }
        let label = if shows_new {
            "Hide new tags".to_owned()
        } else {
            format!("Show {}", count(new, "new tag"))
        };
        page.when(new > 0, |page| {
            page.child(
                h_flex()
                    .mt_4()
                    .child(
                        Button::new("show-new")
                            .label(label)
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editing.shows_new_tags ^= true;
                                cx.notify();
                            })),
                    ),
            )
        })
        .into_any_element()
    }

    /// A tag that changes for these songs, which are all of them unless there's a `song`.
    fn render_edit_tag(
        &self,
        change: &Change,
        songs: &[usize],
        song: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let place = song.map_or_else(|| "all".to_owned(), |song| song.to_string());
        let id = |what: &str| ElementId::Name(format!("{what}-{}-{place}", change.name).into());
        let now = change.now.join("; ");
        let after = change.after.join("; ");
        let is_kept = change.now == change.after;
        let after = match (is_kept, after.is_empty()) {
            (true, true) => "Stays empty",
            (true, false) => "Stays the same",
            (false, true) => "Removed",
            (false, false) => &after,
        };
        let label = match (is_kept, change.is_typed) {
            (true, _) => "Change it",
            (false, true) => "Forget it",
            (false, false) => "Keep mine",
        };
        let (name, songs) = (change.name.clone(), songs.to_vec());
        let is_typed = change.is_typed;
        let now = (!now.is_empty()).then_some(now.as_str());
        render_change(id("tag"), printable(&change.name).into(), now, after, cx)
            .child(
                Button::new(id("keep"))
                    .label(label)
                    .ghost()
                    .disabled(self.editing.is_busy())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let songs = songs.iter().copied();
                        let change = |album: &mut Album| {
                            if is_typed {
                                album.reset_tag(songs, &name);
                            } else {
                                album.keep_tag(songs, &name);
                            }
                        };
                        this.change_edit(change, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_edit_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let editing = &self.editing;
        let plan = &editing.plan;
        let albums = plan.iter().filter(|it| !it.is_empty()).count();
        let songs = plan.iter().map(|it| it.retagged.len()).sum();
        let files = plan.iter().map(|it| it.written.len()).sum();
        let trash = plan.iter().map(|it| it.replaced.len()).sum();
        let parts = [
            (songs, format!("new tags for {}", count(songs, "song"))),
            (files, count(files, "new file")),
            (trash, format!("{} to the trash", count(trash, "file"))),
        ];
        let parts = parts.into_iter().filter(|(count, _)| *count > 0);
        let parts: Vec<_> = parts.map(|(_, text)| text).collect();
        let text: SharedString = if parts.is_empty() {
            "Nothing changes".into()
        } else {
            {
                let parts = sentence(&parts.join(", "));
                format!("{parts}. The sound stays the same.").into()
            }
        };
        let label = if plan.len() > 1 && albums > 0 {
            format!("Change {}", count(albums, "album"))
        } else {
            "Write the changes".to_owned()
        };
        h_flex()
            .flex_none()
            .h(px(64.))
            .px_6()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .id("edit-status")
                    .test_support()
                    .aria_label(text.clone())
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text),
            )
            .child(
                Button::new("cancel-edit")
                    .label("Cancel")
                    .outline()
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_edit(cx))),
            )
            .child(
                Button::new("write-edit")
                    .label(label)
                    .primary()
                    // What's in the box would be lost.
                    .disabled(albums == 0 || editing.target.is_some() || self.is_busy())
                    .on_click(cx.listener(|this, _, _, cx| this.write_edit(cx))),
            )
    }
}

/// A line with something to change.
fn row<L: Into<SharedString>>(
    id: ElementId,
    label: L,
    cx: &Context<MainWindow>,
) -> impl ParentElement + IntoElement + use<L> {
    h_flex()
        .id(id)
        .test_support()
        .aria_label(label)
        .min_h(px(32.))
        .gap_3()
        .border_b_1()
        .border_color(cx.theme().border)
}

/// Files that come and go, and what's good to know.
fn render_files(planned: &Planned, cx: &Context<MainWindow>) -> impl IntoElement + use<> {
    let (muted, warning) = (cx.theme().muted_foreground, cx.theme().warning);
    let line = |what: &'static str, path: &Path| {
        h_flex()
            .min_h(px(28.))
            .gap_3()
            .child(div().w(px(72.)).flex_none().text_color(muted).child(what))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(printable(&path.to_string_lossy())),
            )
    };
    let trashed = planned.replaced.iter();
    let trashed = trashed.map(|(path, _)| line("Trash", path));
    let new = planned.written.iter();
    let new = new.map(|(path, _)| line("New", path));
    let files: Vec<_> = trashed.chain(new).collect();
    let notes = planned.notes.iter().enumerate().map(|(index, note)| {
        let note = sentence(&printable(note));
        div()
            .id(("edit-note", index))
            .test_support()
            .aria_label(note.clone())
            .text_color(warning)
            .child(note)
    });
    let notes: Vec<_> = notes.collect();
    v_flex()
        .when(!files.is_empty(), |page| page.child(heading("Other files")))
        .children(files)
        .when(!notes.is_empty(), |page| {
            page.child(heading("Good to know"))
        })
        .children(notes)
}

/// The values that these songs will have for a tag, if they're the same.
pub(super) fn shared_values(songs: &[Tags], name: &str) -> Option<Vec<String>> {
    let values = |tags: &Tags| tags.named(name).map(str::to_owned).collect::<Vec<_>>();
    let mut values = songs.iter().map(values);
    let first = values.next()?;
    values.all(|other| other == first).then_some(first)
}

fn song_title(album: &Album, song: usize) -> String {
    let song = &album.found.songs[song];
    let name = || song.path.file_name().unwrap_or_default().to_string_lossy();
    let title = song.tags.first(Key::Title).map(Into::into);
    printable(&title.unwrap_or_else(name))
}
