//! The last steps: every file that would change, and the import itself.

use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt, Window, div, px};
use recension_engine::core::import::Content;
use recension_engine::core::text::{count, printable, size};
use recension_engine::import::run::Summary;
use recension_engine::import::{Album, CoverOrigin, Import, Lyrics, Plan, Planned, Status};

use super::{Done, Progress, Step, Work};
use crate::lines::{Line, Lines};
use crate::main_window::MainWindow;
use crate::rows::short_format;
use crate::sidebar::Page;

impl MainWindow {
    pub(super) fn render_import_plan(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(plan) = &self.importing.plan else {
            return div().into_any_element();
        };
        let ready = plan.albums.iter().filter(|it| it.status == Status::Ready);
        let (albums, files) = ready.fold((0, 0), |(albums, files), it| {
            (albums + 1, files + it.plan.files.len())
        });
        let open = |it: &&Planned| matches!(it.status, Status::Undecided(_) | Status::Impossible);
        let open = plan.albums.iter().filter(open);
        let open = open.count();
        let mut text = format!(
            "{} with {}, up to {}.",
            count(albums, "album"),
            count(files, "new file"),
            size(plan.library.needed)
        );
        if open > 0 {
            text.push_str(&format!(" {} left out for now.", count(open, "album")));
        }
        text.push_str(if self.engine.config().trash_originals {
            " The original files go to the trash."
        } else {
            " The original files stay where they are."
        });
        let short = [
            (plan.library, "Your library"),
            (plan.work, "The work folder"),
        ];
        let short = short.into_iter().filter(|(space, _)| space.is_short());
        let danger = cx.theme().danger;
        let short = short.map(|(space, name)| {
            let free = size(space.free.unwrap_or(0));
            let text = format!(
                "{name} only has {free} left, but this may need {}.",
                size(space.needed)
            );
            div()
                .flex_none()
                .px_7()
                .py_3()
                .text_sm()
                .text_color(danger)
                .child(text)
        });
        let run = (albums > 0).then(|| {
            Button::new("run-import")
                .label(format!("Import {}", count(albums, "album")))
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.run_import(cx)))
        });
        let buttons = [self.back_button(Step::Review, cx)].into_iter().chain(run);
        v_flex()
            .flex_1()
            .min_h_0()
            .children(short)
            .child(
                self.importing
                    .files
                    .render("import-line", |this| &this.importing.files, cx),
            )
            .child(self.render_import_buttons(text, buttons, cx))
            .into_any_element()
    }

    fn run_import(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let (Some(import), Some(plan)) = (&self.importing.import, &self.importing.plan) else {
            return;
        };
        let ready = |it: &&Planned| it.status == Status::Ready;
        let songs = plan.albums.iter().filter(ready);
        let progress = Progress {
            total: songs.map(|it| it.content.songs.len()).sum(),
            ..Progress::default()
        };
        let running = import.run(plan);
        self.importing.step = Step::Run;
        self.start_import_work(Work::Importing(running, progress), cx);
    }

    pub(super) fn finish_import(&mut self, summary: &Summary) {
        let Some(import) = self.importing.import.take() else {
            return;
        };
        let imported = count(summary.imported.len(), "album");
        let mut text = format!("Imported {imported}");
        if !summary.failures.is_empty() {
            let failed = count(summary.failures.len(), "album");
            text.push_str(&format!(
                ". {failed} didn't work, and nothing changed for them"
            ));
        }
        if summary.cancelled {
            text.push_str(". Stopped early");
        }
        self.importing.reset();
        self.importing.step = Step::Run;
        self.importing.done = Some(Done {
            text: text.into(),
            lines: summary_lines(&import, summary),
        });
    }

    pub(super) fn render_import_run(&self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(Work::Importing(_, progress)) = &self.importing.work {
            return self.render_importing(progress, cx);
        }
        let again = Button::new("import-more")
            .label("Import more")
            .outline()
            .on_click(cx.listener(|this, _, _, cx| {
                this.importing.reset();
                cx.notify();
            }));
        let Some(done) = &self.importing.done else {
            return v_flex()
                .flex_1()
                .child(div().flex_1())
                .child(self.render_import_buttons("", [again], cx))
                .into_any_element();
        };
        let copy = self.engine.config().lossy_copy.is_some().then(|| {
            Button::new("import-to-copy")
                .label("Update the lossy copy")
                .outline()
                .on_click(cx.listener(|this, _, _, cx| this.show(Page::LossyCopy, cx)))
        });
        let albums = Button::new("import-to-albums")
            .label("Show the albums")
            .primary()
            .on_click(cx.listener(|this, _, _, cx| this.show(Page::Albums, cx)));
        let buttons = [again].into_iter().chain(copy).chain([albums]);
        v_flex()
            .flex_1()
            .min_h_0()
            .child(done.lines.render(
                "import-result",
                |this| {
                    // It's only drawn while there's one.
                    let done = this.importing.done.as_ref();
                    done.map_or(&this.importing.files, |done| &done.lines)
                },
                cx,
            ))
            .child(self.render_import_buttons(done.text.clone(), buttons, cx))
            .into_any_element()
    }

    fn render_importing(&self, progress: &Progress, cx: &mut Context<Self>) -> AnyElement {
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let cancel = self.cancel_import_button("Stop", cx);
        let text = SharedString::from(format!(
            "{} of {} ready",
            progress.done,
            count(progress.total, "song")
        ));
        let value = progress.done as f32 / progress.total.max(1) as f32 * 100.;
        let importing = &self.importing;
        let albums = importing.import.iter().zip(&importing.plan);
        let albums = albums.flat_map(|(import, plan)| import.albums.iter().zip(&plan.albums));
        let albums = albums.enumerate();
        let albums = albums.filter(|(_, (_, planned))| planned.status == Status::Ready);
        let albums = albums.map(|(position, (album, _))| {
            let status = match position.cmp(&progress.album) {
                std::cmp::Ordering::Less => "Done",
                std::cmp::Ordering::Equal if progress.is_moving_in => "Moving into the library",
                std::cmp::Ordering::Equal => "Checking and converting",
                std::cmp::Ordering::Greater => "Waiting",
            };
            h_flex()
                .h(px(60.))
                .gap_4()
                .border_b_1()
                .border_color(border)
                .child(self.render_import_cover(position, px(40.), cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(printable(&album.title())),
                )
                .child(div().text_sm().text_color(muted).child(status))
        });
        let page = v_flex()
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
            .child(Bar::new("import-progress").value(value))
            .child(div().text_sm().text_color(muted).child(
                "Albums only appear in your library when they're complete and checked. \
                 You can go to other pages meanwhile.",
            ))
            .child(h_flex().child(cancel))
            .child(v_flex().children(albums));
        div()
            .flex_1()
            .min_h_0()
            .child(div().size_full().child(page).overflow_y_scrollbar())
            .into_any_element()
    }
}

/// Everything that would happen, album by album.
pub(super) fn plan_lines(import: &Import, plan: &Plan) -> Lines {
    let mut lines = Vec::new();
    for (album, planned) in import.albums.iter().zip(&plan.albums) {
        if album.is_skipped {
            continue;
        }
        lines.push(Line::heading(&album.title()));
        let nothing = Path::new("");
        match &planned.status {
            Status::Skipped => lines.push(Line::new("Skip", nothing, "It won't be imported")),
            Status::Undecided(questions) => {
                let questions = questions.iter().map(ToString::to_string);
                lines.extend(questions.map(|it| Line::warning("Decide", nothing, &it)));
            }
            Status::Impossible => {
                let problems = planned.plan.problems.iter().map(ToString::to_string);
                lines.extend(problems.map(|it| Line::warning("Problem", nothing, &it)));
            }
            Status::Ready => album_lines(album, planned, &mut lines),
        }
    }
    if !plan.left_out.is_empty() {
        lines.push(Line::heading("Stays where it is"));
        let files = plan.left_out.iter();
        lines.extend(files.map(|file| Line::new("Stays", file, "")));
    }
    Lines::new(lines)
}

fn album_lines(album: &Album, planned: &Planned, lines: &mut Vec<Line>) {
    let notes = planned.plan.notes.iter().map(ToString::to_string);
    lines.extend(notes.map(|it| Line::warning("Note", Path::new(""), &it)));
    let replaced = planned.plan.replaced.iter();
    lines.extend(replaced.map(|file| Line::warning("Trash", file, "the new one replaces it")));
    for file in &planned.plan.files {
        let details = match file.content {
            Content::Song(song, conversion) => {
                let song = &album.songs[song];
                let name = song.path.file_name().unwrap_or_default().to_string_lossy();
                conversion.map_or_else(
                    || format!("from {name}, {}", short_format(Some(&song.audio))),
                    |to| {
                        let rate = f64::from(to.sample_rate) / 1000.0;
                        let from = short_format(Some(&song.audio));
                        format!("from {name}, {from} to {}/{rate}", to.bit_depth)
                    },
                )
            }
            Content::Lyrics(song) => match album.songs[song].lyrics {
                Lyrics::Online(_) => "found online".to_owned(),
                _ => "came with the song".to_owned(),
            },
            Content::Cover => match album.cover.as_ref().map(|cover| &cover.origin) {
                Some(CoverOrigin::Release | CoverOrigin::OtherEdition) => "found online",
                _ => "came with the album",
            }
            .to_owned(),
        };
        lines.push(Line::new("New", &file.path, &details));
    }
}

fn summary_lines(import: &Import, summary: &Summary) -> Lines {
    let title = |album: usize| import.albums[album].title();
    let failures = summary
        .failures
        .iter()
        .map(|(album, error)| Line::warning("Failed", Path::new(&title(*album)), error));
    let kept = summary.kept_originals.iter();
    let kept = kept.map(|(file, error)| Line::warning("Not trashed", file, error));
    let imported = summary.imported.iter();
    let imported = imported.map(|&album| Line::new("Imported", Path::new(&title(album)), ""));
    Lines::new(failures.chain(kept).chain(imported).collect())
}
