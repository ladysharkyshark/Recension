//! Goes through everything with a problem, one by one.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, SharedString, Stateful, TestSupportExt, Window, div, px};
use recension_engine::core::problem::{Problem, ProblemKind};
use recension_engine::core::tags::Key;
use recension_engine::core::text::{count, printable};

use crate::covers;
use crate::info::{Selected, path};
use crate::main_window::MainWindow;
use crate::problems::can_fix;
use crate::rows::names;
use crate::sentence;
use crate::sidebar::{Page, thousands};

impl MainWindow {
    /// The position of what's selected in the list.
    fn queue_row(&self) -> Option<usize> {
        let album = self.selected_album().map(Selected::Album);
        let selected = album.or(self.selected)?;
        self.queue.iter().position(|&item| item == selected)
    }

    /// Starts with the first one, unless one of them is already selected.
    pub fn start_queue(&mut self) {
        if self.queue_row().is_none() {
            self.selected = self.queue.first().copied();
        }
        self.queue_list.show(self.queue_row().unwrap_or(0));
    }

    fn go_to_queue_row(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(&item) = self.queue.get(row) {
            self.queue_list.show(row);
            self.select(item, cx);
        }
    }

    pub fn go_to_next_in_queue(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.queue_row() {
            self.go_to_queue_row(row + 1, cx);
        }
    }

    pub fn render_to_fix(
        &self,
        kind: ProblemKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if kind == ProblemKind::Format && self.convert.is_open() {
            return self.render_convert(cx);
        }
        let Some(row) = self.queue_row() else {
            let is_searching = self.library.count(kind) > 0;
            let text = if is_searching {
                "Nothing here matches the search"
            } else {
                "Nothing to fix"
            };
            return h_flex()
                .id("nothing-to-fix")
                .test_support()
                .size_full()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .into_any_element();
        };
        let list = self.queue_list.render(
            self.queue.len(),
            Some(row),
            Self::go_to_queue_row,
            Self::render_queue_row,
            cx,
        );
        let page = match self.queue[row] {
            Selected::Album(position) => self.render_album_to_fix(kind, position, window, cx),
            Selected::Unreadable(position) => {
                let file = &self.library.unreadable()[position];
                let title = file.path.file_name().unwrap_or_default().to_string_lossy();
                v_flex()
                    .child(heading(printable(&title)))
                    .child(field("Problem", printable(&file.error), cx))
                    .child(field("File", path(&file.path), cx))
                    .into_any_element()
            }
            // The list only has albums and unreadable files.
            Selected::Track(_) => div().into_any_element(),
        };
        let position = format!("{} of {}", thousands(row + 1), thousands(self.queue.len()));
        let buttons = h_flex()
            .flex_none()
            .h(px(64.))
            .px_6()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("previous")
                    .label("Previous")
                    .outline()
                    .disabled(row == 0)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.go_to_queue_row(row.saturating_sub(1), cx);
                    })),
            )
            .child(
                Button::new("next")
                    .label("Next")
                    .outline()
                    .disabled(row + 1 == self.queue.len())
                    .on_click(cx.listener(|this, _, _, cx| this.go_to_next_in_queue(cx))),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("queue-position")
                    .test_support()
                    .aria_label(position.clone())
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(position),
            );
        h_flex()
            .size_full()
            .items_start()
            .child(list)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div().flex_1().min_h_0().child(
                            div()
                                .size_full()
                                .child(div().p_6().child(page))
                                .overflow_y_scrollbar(),
                        ),
                    )
                    .child(buttons),
            )
            .into_any_element()
    }

    fn render_queue_row(
        &self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = match self.queue[row] {
            Selected::Album(position) if self.page == Page::ToFix(ProblemKind::MusicBrainz) => {
                self.render_pick_label(position, cx)
            }
            _ => None,
        };
        let (picture, title, below) = match self.queue[row] {
            Selected::Unreadable(position) => {
                let file = &self.library.unreadable()[position].path;
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                let folder = file.parent().map(path).unwrap_or_default();
                let icon = Icon::new(IconName::FileX).into_any_element();
                (icon, printable(&name), folder)
            }
            Selected::Album(position) => {
                let album = &self.library.albums()[position];
                let (title, artist) = names(album);
                let cover = covers::render(&self.covers, position, px(36.), window, cx);
                (cover, printable(title), printable(artist))
            }
            Selected::Track(_) => (div().into_any_element(), String::new(), String::new()),
        };
        h_flex()
            .id(("queue", row))
            .aria_label(title.clone())
            .h(px(56.))
            .px_3()
            .gap_3()
            .child(picture)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_medium().truncate().child(title))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(below),
                    ),
            )
            .children(label)
    }

    /// The button that looks for whatever an album lacks.
    fn fix_button(&self, kind: ProblemKind, album: usize, cx: &mut Context<Self>) -> Button {
        let label = match kind {
            ProblemKind::Lyrics => "Find lyrics",
            ProblemKind::Cover => "Find a cover",
            ProblemKind::MusicBrainz => "Get the release's tags",
            _ => "Fix the tags",
        };
        Button::new("fix-album")
            .label(label)
            .primary()
            .disabled(self.is_busy())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(Selected::Album(album));
                this.fix_albums(&[album], &[kind], cx);
            }))
    }

    fn render_album_to_fix(
        &self,
        kind: ProblemKind,
        position: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let album = &self.library.albums()[position];
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let (title, artist) = names(album);
        let year = album.year.map(|year| format!(", {year}"));
        let of_kind = |problems: &[Problem]| -> Vec<Problem> {
            let problems = problems.iter().copied();
            problems.filter(|problem| problem.kind() == kind).collect()
        };
        let affected: Vec<_> = self.library.tracks()[album.tracks.clone()]
            .iter()
            .map(|track| (track, of_kind(&track.problems)))
            .filter(|(_, problems)| !problems.is_empty())
            .collect();
        let of_album = of_kind(&album.problems);
        let summary = (!affected.is_empty()).then(|| {
            let total = album.tracks.len();
            format!("{} of {}", affected.len(), count(total, "track"))
        });
        let tracks = affected
            .iter()
            .enumerate()
            .map(|(index, (track, problems))| {
                let title = track.track.tags.first(Key::Title).map(printable);
                let problem = match kind {
                    ProblemKind::Format => track.track.audio.to_string(),
                    _ => describe(problems),
                };
                h_flex()
                    .id(("track-to-fix", index))
                    .test_support()
                    .aria_label(problem.clone())
                    .min_h(px(34.))
                    .gap_3()
                    .text_sm()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .min_w(px(24.))
                            .flex_none()
                            .text_color(muted)
                            .child(track.position().unwrap_or_default()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(title.unwrap_or_else(|| path(&track.track.path))),
                    )
                    .child(div().flex_none().text_color(muted).child(problem))
            });
        let convert = (kind == ProblemKind::Format)
            .then(|| self.render_convert_buttons(position, cx))
            .into_iter()
            .flatten();
        v_flex()
            .child(
                h_flex()
                    .items_start()
                    .gap_5()
                    .child(covers::render(&self.covers, position, px(140.), window, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(heading(printable(title)))
                            .child(
                                div().text_color(muted).child(printable(&format!(
                                    "{artist}{}",
                                    year.unwrap_or_default()
                                ))),
                            )
                            .child(
                                h_flex()
                                    .mt_3()
                                    .gap_2()
                                    .flex_wrap()
                                    .when(can_fix(kind), |row| {
                                        row.child(self.fix_button(kind, position, cx)).child(
                                            Button::new("edit-album")
                                                .label("Edit by hand")
                                                .outline()
                                                .disabled(self.is_busy())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.edit_by_hand(position, None, cx);
                                                })),
                                        )
                                    })
                                    .children(convert)
                                    .child(
                                        Button::new("show-in-albums")
                                            .label("Show in Albums")
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.selected = Some(Selected::Album(position));
                                                this.show(Page::Albums, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .when(kind == ProblemKind::MusicBrainz, |page| {
                page.child(self.render_pick(position, cx))
            })
            .when(!of_album.is_empty(), |page| {
                page.child(field("Album", describe(&of_album), cx))
            })
            .children(summary.map(|summary| div().mt_5().mb_1().font_semibold().child(summary)))
            .children(tracks)
            .child(field("Folder", path(&album.folder), cx))
            .into_any_element()
    }
}

/// Like `No lyrics, no title`.
fn describe(problems: &[Problem]) -> String {
    let problems: Vec<_> = problems.iter().map(Problem::to_string).collect();
    sentence(&problems.join(", "))
}

fn heading(text: String) -> impl IntoElement {
    Label::new(text)
        .id("title-to-fix")
        .selectable(true)
        .text_2xl()
        .line_height(px(32.))
        .font_semibold()
}

fn field(name: &'static str, value: String, cx: &Context<MainWindow>) -> impl IntoElement + use<> {
    h_flex()
        .mt_4()
        .items_start()
        .text_sm()
        .child(
            div()
                .w(px(90.))
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .child(name),
        )
        .child(
            div().flex_1().min_w_0().child(
                Label::new(value)
                    .id(SharedString::from(name))
                    .selectable(true),
            ),
        )
}
