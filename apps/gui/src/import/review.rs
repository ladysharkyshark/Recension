//! The third step: the tags, the cover, and what's left to decide.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, ElementId, SharedString, TestSupportExt, div, px};
use recension_engine::core::import::{OnDuplicate, Question as Place};
use recension_engine::core::library::Library;
use recension_engine::core::lyrics::has_timestamps;
use recension_engine::core::tags::Key;
use recension_engine::core::text::{count, printable};
use recension_engine::import::{Album, CoverOrigin, Lyrics, Question};
use recension_engine::matching::releases::tags::Change;

use super::Step;
use crate::main_window::MainWindow;
use crate::release::{heading, render_change};
use crate::rows::short_format;
use crate::sentence;

/// How many lines of the lyrics to show.
const PREVIEW: usize = 6;

impl MainWindow {
    pub(super) fn render_review(&self, cx: &mut Context<Self>) -> AnyElement {
        let importing = &self.importing;
        let position = importing.album;
        let (Some(import), Some(plan)) = (&importing.import, &importing.plan) else {
            return div().into_any_element();
        };
        let Some(album) = import.albums.get(position) else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let artist = album.candidate().map(|it| &it.release.artist);
        let artist = artist.or(album.files.artist.as_ref());
        let release = album.candidate().map_or_else(
            || "Keeps its own tags".to_owned(),
            |it| printable(&it.release.details()),
        );
        let songs = count(album.songs.len(), "song");
        let with_lyrics = album.songs.iter().filter_map(|song| song.lyrics.text());
        let (synced, plain): (Vec<_>, Vec<_>) = with_lyrics.partition(|text| has_timestamps(text));
        let lyrics = match (synced.len(), plain.len()) {
            (0, 0) => "No lyrics".to_owned(),
            (synced, 0) => format!("Lyrics for {synced} of {songs}"),
            (synced, plain) => format!(
                "Lyrics for {} of {songs}, {plain} without timestamps",
                synced + plain
            ),
        };
        let warnings = album.warnings.iter().chain(&album.unanswered);
        let warnings = warnings.map(|text| {
            div()
                .text_color(cx.theme().warning)
                .child(sentence(&printable(text)))
        });
        let top = h_flex()
            .items_start()
            .gap_5()
            .child(self.render_import_cover(position, px(140.), cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_2xl()
                            .line_height(px(32.))
                            .font_semibold()
                            .child(printable(&album.title())),
                    )
                    .child(printable(artist.map_or("Unknown artist", String::as_str)))
                    .child(div().text_color(muted).child(release))
                    .child(div().mt_2().child(cover_text(album)))
                    .child(lyrics)
                    .children(warnings),
            );
        let mut questions = Vec::new();
        for question in album.questions() {
            if let Question::Release(_) = question {
                questions.push(
                    self.question(
                        "Which release is it?",
                        [Button::new("back-to-match")
                            .label("Have a look")
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.go_to_import_step(Step::Match, cx);
                            }))],
                        cx,
                    )
                    .into_any_element(),
                );
            }
        }
        for question in &plan.albums[position].plan.questions {
            questions.push(match question {
                Place::Duplicate(existing) => {
                    self.render_duplicate(album, import.library(), existing, cx)
                }
                Place::ArtistFolder { new, existing } => {
                    self.render_artist_folder(album, new, existing, cx)
                }
            });
        }
        for song in 0..album.songs.len() {
            if let Some(versions) = importing.versions.get(&(position, song)) {
                questions.push(self.render_versions(album, song, versions, cx));
            }
        }
        let page = v_flex()
            .p_6()
            .gap_1()
            .text_sm()
            .child(top)
            .children(questions)
            .child(self.render_import_tags(album, cx));
        let next = Button::new("import-next")
            .label("Make the plan")
            .primary()
            .on_click(cx.listener(|this, _, _, cx| this.go_to_import_step(Step::Plan, cx)));
        let buttons = [self.back_button(Step::Match, cx), next];
        let text = "Other tags of the album are kept, unless you remove them.";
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
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(div().size_full().child(page).overflow_y_scrollbar()),
                    ),
            )
            .child(self.render_import_buttons(text, buttons, cx))
            .into_any_element()
    }

    /// Something to decide, with a button for each answer.
    fn question(
        &self,
        title: impl Into<SharedString>,
        answers: impl IntoIterator<Item = Button>,
        cx: &Context<Self>,
    ) -> gpui_kit::Div {
        let is_busy = self.importing.is_busy();
        v_flex()
            .mt_5()
            .p_4()
            .gap_3()
            .rounded(px(8.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .child(div().font_semibold().child(title.into()))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(answers.into_iter().map(|answer| answer.disabled(is_busy))),
            )
    }

    fn render_duplicate(
        &self,
        album: &Album,
        library: &Library,
        existing: &[usize],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let answers = [
            ("duplicate-skip", "Keep the old one", OnDuplicate::Skip),
            ("duplicate-both", "Keep both", OnDuplicate::KeepBoth),
            (
                "duplicate-replace",
                "Replace the old one",
                OnDuplicate::Replace,
            ),
        ]
        .map(|(id, label, answer)| {
            choice(id, label, album.answers.duplicate == Some(answer)).on_click(cx.listener(
                move |this, _, _, cx| {
                    let change = |album: &mut Album| album.answers.duplicate = Some(answer);
                    this.change_import(change, cx);
                },
            ))
        });
        let rows = duplicate_rows(album, library, existing);
        let muted = cx.theme().muted_foreground;
        let rows = rows.into_iter().enumerate().map(|(index, (name, values))| {
            let label = format!("{name}: {}", values.join(" / "));
            let cells = values.into_iter().map(|value| {
                let value = printable(&value);
                div().flex_1().min_w_0().truncate().child(value)
            });
            h_flex()
                .id(("duplicate", index))
                .test_support()
                .aria_label(label)
                .gap_3()
                .min_h(px(28.))
                .border_b_1()
                .border_color(cx.theme().border)
                .child(div().w(px(90.)).flex_none().text_color(muted).child(name))
                .children(cells)
        });
        let note = match album.answers.duplicate {
            Some(OnDuplicate::Replace) => {
                "The old one goes to the trash once the new one is complete and checked."
            }
            Some(OnDuplicate::KeepBoth) => "The new one gets a folder with another name.",
            Some(OnDuplicate::Skip) => "The new one won't be imported.",
            None => "It won't be imported before you decide.",
        };
        self.question("This album is already in your library", answers, cx)
            .children(rows)
            .child(div().text_color(muted).child(note))
            .into_any_element()
    }

    fn render_artist_folder(
        &self,
        album: &Album,
        new: &str,
        existing: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let names = existing.iter().map(String::as_str).chain([new]);
        let answers: Vec<_> = names
            .enumerate()
            .map(|(index, name)| {
                let is_chosen = album.answers.artist_folder.as_deref() == Some(name);
                let label = if index == existing.len() {
                    printable(&format!("{name} (new)"))
                } else {
                    printable(name)
                };
                let name = name.to_owned();
                choice(("artist-folder", index), label, is_chosen).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let name = name.clone();
                        let change = |album: &mut Album| album.answers.artist_folder = Some(name);
                        this.change_import(change, cx);
                    },
                ))
            })
            .collect();
        let title = "The artist already has a folder with another name. Which one should it be?";
        self.question(title, answers, cx).into_any_element()
    }

    /// Lets someone choose between different lyrics for the same song.
    fn render_versions(
        &self,
        album: &Album,
        song: usize,
        versions: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = &album.songs[song].lyrics;
        let mut answers = Vec::new();
        for (index, version) in versions.iter().enumerate() {
            let is_chosen = matches!(current, Lyrics::Own(text) if text == version);
            let version = version.clone();
            let label = format!("Version {}", index + 1);
            answers.push(
                choice(lyrics_id(song, index), label, is_chosen).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let lyrics = Lyrics::Own(version.clone());
                        this.change_import(|album| album.songs[song].lyrics = lyrics, cx);
                    },
                )),
            );
        }
        let none = choice(
            lyrics_id(song, versions.len()),
            "No lyrics",
            *current == Lyrics::None,
        );
        answers.push(none.on_click(cx.listener(move |this, _, _, cx| {
            this.change_import(|album| album.songs[song].lyrics = Lyrics::None, cx);
        })));
        let muted = cx.theme().muted_foreground;
        let previews = versions.iter().enumerate().map(|(index, version)| {
            let kind = if has_timestamps(version) {
                "synced"
            } else {
                "without timestamps"
            };
            let lines = version.lines().filter(|line| !line.trim().is_empty());
            let total = count(lines.clone().count(), "line");
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().font_medium().child(format!("Version {}", index + 1)))
                .child(div().text_color(muted).child(format!("{total}, {kind}")))
                .children(
                    lines
                        .take(PREVIEW)
                        .map(|line| div().truncate().child(printable(line))),
                )
        });
        let title = format!("Which lyrics are right for {}?", song_title(album, song));
        self.question(title, answers, cx)
            .child(h_flex().items_start().gap_4().children(previews))
            .into_any_element()
    }

    fn render_import_tags(&self, album: &Album, cx: &mut Context<Self>) -> AnyElement {
        let (shared, songs) = album.all_changes();
        let shows_new = self.importing.shows_new_tags;
        let is_new = |change: &&Change| change.now.is_empty();
        let new =
            shared.iter().filter(is_new).count() + songs.iter().flatten().filter(is_new).count();
        let is_shown = |change: &&Change| shows_new || !change.now.is_empty();
        let all: Vec<_> = (0..album.songs.len()).collect();
        let mut page = v_flex().child(heading("Tags that will change"));
        let changed = shared.iter().filter(is_shown);
        for change in changed {
            page = page.child(self.render_import_tag(album, change, &all, cx));
        }
        for (song, changes) in songs.iter().enumerate() {
            let mut changes = changes.iter().filter(is_shown).peekable();
            if changes.peek().is_none() {
                continue;
            }
            let title = format!("{}. {}", song + 1, song_title(album, song));
            page = page.child(div().mt_4().mb_1().font_medium().child(title));
            for change in changes {
                page = page.child(self.render_import_tag(album, change, &[song], cx));
            }
        }
        let label = if shows_new {
            "Hide new tags".to_owned()
        } else {
            format!("Show {}", count(new, "new tag"))
        };
        let page = page.when(new > 0, |page| {
            page.child(
                h_flex().mt_4().child(
                    Button::new("show-new-tags")
                        .label(label)
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.importing.shows_new_tags ^= true;
                            cx.notify();
                        })),
                ),
            )
        });
        let leftovers = album.leftovers();
        if leftovers.is_empty() {
            return page.into_any_element();
        }
        let leftovers = leftovers.into_iter().map(|tag| {
            let is_removed = album.removed.contains(&tag.name);
            let id = |what: &str| ElementId::Name(format!("{what}-{}", tag.name).into());
            let after = if is_removed {
                "Removed"
            } else {
                "Stays the same"
            };
            let now = tag.to_string();
            let row = render_change(
                id("leftover"),
                printable(&tag.name).into(),
                Some(&now),
                after,
                cx,
            );
            let button = Button::new(id("remove"))
                .label(if is_removed { "Keep it" } else { "Remove" })
                .ghost()
                .disabled(self.importing.is_busy());
            row.child(button.on_click(cx.listener(move |this, _, _, cx| {
                let change = |album: &mut Album| {
                    if !album.removed.remove(&tag.name) {
                        album.removed.insert(tag.name.clone());
                    }
                };
                this.change_import(change, cx);
            })))
        });
        page.child(heading("Tags that the release doesn't have"))
            .children(leftovers)
            .into_any_element()
    }

    /// A tag that changes for all of these songs.
    fn render_import_tag(
        &self,
        album: &Album,
        change: &Change,
        songs: &[usize],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = change.name;
        let is_kept = songs.iter().all(|&song| album.kept.contains(&(song, name)));
        let place = if songs.len() == album.songs.len() {
            "all".to_owned()
        } else {
            songs[0].to_string()
        };
        let id = |what: &str| ElementId::Name(format!("{what}-{name}-{place}").into());
        let now = change.now.join("; ");
        let after = change.after.join("; ");
        let after = match (is_kept, now.is_empty()) {
            (true, true) => "Stays empty",
            (true, false) => "Stays the same",
            _ if after.is_empty() => "Removed",
            _ => &after,
        };
        let songs = songs.to_vec();
        let now = (!now.is_empty()).then_some(now.as_str());
        render_change(id("tag"), name.into(), now, after, cx)
            .child(
                Button::new(id("keep"))
                    .label(if is_kept { "Change it" } else { "Keep mine" })
                    .ghost()
                    .disabled(self.importing.is_busy())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let change = |album: &mut Album| {
                            for &song in &songs {
                                if is_kept {
                                    album.kept.remove(&(song, name));
                                } else {
                                    album.kept.insert((song, name));
                                }
                            }
                        };
                        this.change_import(change, cx);
                    })),
            )
            .into_any_element()
    }
}

/// A button for an answer, which stands out if it's the current one.
fn choice(id: impl Into<ElementId>, label: impl Into<SharedString>, is_chosen: bool) -> Button {
    let button = Button::new(id).label(label);
    if is_chosen {
        button.primary()
    } else {
        button.outline()
    }
}

fn lyrics_id(song: usize, version: usize) -> ElementId {
    ElementId::Name(format!("lyrics-{song}-{version}").into())
}

fn song_title(album: &Album, song: usize) -> String {
    let song = &album.songs[song];
    let name = || song.path.file_name().unwrap_or_default().to_string_lossy();
    let title = song.tags.first(Key::Title).map(Into::into);
    printable(&title.unwrap_or_else(name))
}

fn cover_text(album: &Album) -> String {
    match album.cover.as_ref().map(|cover| &cover.origin) {
        Some(CoverOrigin::File(file, _)) => {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            printable(&format!("Cover from {name}"))
        }
        Some(CoverOrigin::Song(_)) => "Cover from inside of the songs".to_owned(),
        Some(CoverOrigin::Release) => "Cover from the Cover Art Archive".to_owned(),
        Some(CoverOrigin::OtherEdition) => {
            "Cover from the Cover Art Archive, for another edition".to_owned()
        }
        None => "No cover".to_owned(),
    }
}

/// Compares a new album with the ones in the library. The first value is the new one's.
fn duplicate_rows(
    album: &Album,
    library: &Library,
    existing: &[usize],
) -> Vec<(&'static str, Vec<String>)> {
    let old: Vec<_> = existing.iter().map(|&it| &library.albums()[it]).collect();
    let audio = |song: usize| &album.songs[song].audio;
    let is_shared = (1..album.songs.len())
        .all(|it| short_format(Some(audio(it))) == short_format(Some(audio(0))));
    let release = album.candidate().map(|it| it.release.details());
    let lyrics = album
        .songs
        .iter()
        .filter(|song| song.lyrics.text().is_some());
    let mut rows = vec![
        ("", vec!["New".to_owned()]),
        ("Folder", vec![album.folder.to_string_lossy().into_owned()]),
        (
            "Edition",
            vec![release.unwrap_or_else(|| "Unknown".to_owned())],
        ),
        ("Format", vec![short_format(is_shared.then(|| audio(0)))]),
        ("Songs", vec![album.songs.len().to_string()]),
        ("Lyrics", vec![lyrics.count().to_string()]),
    ];
    for old in old {
        let tracks = &library.tracks()[old.tracks.clone()];
        let first = tracks.first().map(|track| &track.track.tags);
        let edition = ["DATE", "RELEASECOUNTRY", "MEDIA", "LABEL", "CATALOGNUMBER"];
        let edition = edition.iter().filter_map(|name| first?.named(name).next());
        let edition: Vec<_> = edition.collect();
        let edition = if edition.is_empty() {
            "Unknown".to_owned()
        } else {
            edition.join(", ")
        };
        let lyrics = tracks.iter().filter(|track| !track.lyrics.is_empty());
        let values = [
            "In your library".to_owned(),
            old.folder.to_string_lossy().into_owned(),
            edition,
            short_format(library.shared_format(old)),
            tracks.len().to_string(),
            lyrics.count().to_string(),
        ];
        for (row, value) in rows.iter_mut().zip(values) {
            row.1.push(value);
        }
    }
    rows
}
