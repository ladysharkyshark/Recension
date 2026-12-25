//! Converts songs. This takes the place of the list on the "Format" page until it's done.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt, div};
use recension_engine::Running;
use recension_engine::convert::Prepared;
use recension_engine::core::text::count;
use recension_engine::import::run;
use recension_engine::scan;

use crate::lines::{Line, Lines};
use crate::lossy::is_running;
use crate::main_window::{MainWindow, POLL};
use crate::sentence;
use crate::sidebar::Page;

/// What's happening.
#[derive(Default)]
enum Step {
    /// The page has its normal list.
    #[default]
    Start,
    Planning(Running<scan::Event, Option<Prepared>>, Option<scan::Event>),
    Planned(Box<Prepared>),
    Running {
        // Dropping this one first cancels it.
        running: Running<run::Event, run::Summary>,
        newest: Option<run::Event>,
        prepared: Box<Prepared>,
    },
    Done(SharedString),
    Failed(SharedString),
}

#[derive(Default)]
pub struct Convert {
    step: Step,
    /// What the list says.
    lines: Lines,
}

impl Convert {
    /// Whether it's using the library.
    pub const fn is_busy(&self) -> bool {
        matches!(self.step, Step::Planning(..) | Step::Running { .. })
    }

    /// Whether to show this instead of the list.
    pub const fn is_open(&self) -> bool {
        !matches!(self.step, Step::Start)
    }

    fn go_to(&mut self, step: Step) {
        if let Step::Planned(prepared) = &step {
            self.lines = Lines::new(plan_lines(prepared));
        }
        self.step = step;
    }

    /// Returns whether it's still going.
    fn check(&mut self) -> bool {
        let is_going = match &mut self.step {
            Step::Planning(running, newest) => is_running(running, newest),
            Step::Running {
                running, newest, ..
            } => is_running(running, newest),
            _ => false,
        };
        if is_going {
            return true;
        }
        let failed =
            |error: recension_engine::Error| Step::Failed(sentence(&error.to_string()).into());
        let next = match std::mem::take(&mut self.step) {
            Step::Planning(running, _) => match running.finish() {
                Ok(Some(prepared)) => Step::Planned(Box::new(prepared)),
                Ok(None) => Step::Start,
                Err(error) => failed(error),
            },
            Step::Running {
                running, prepared, ..
            } => match running.finish() {
                Ok(summary) => {
                    self.lines = Lines::new(summary_lines(&prepared, &summary));
                    Step::Done(summary_text(&summary).into())
                }
                Err(error) => {
                    self.lines = Lines::default();
                    failed(error)
                }
            },
            step => step,
        };
        self.go_to(next);
        false
    }
}

/// What needs attention comes first.
fn plan_lines(prepared: &Prepared) -> Vec<Line> {
    let kept = prepared.kept_originals.iter();
    let kept = kept.map(|(file, error)| Line::warning("Not in trash", file, error));
    let left_out = prepared
        .left_out()
        .iter()
        .map(|(song, reason)| Line::warning("Stays", song, &reason.to_string()));
    let albums = prepared.albums().iter().flat_map(|album| {
        let songs = prepared.describe(album).into_iter();
        let songs = songs.map(|line| Line::new("Convert", Path::new(&line), ""));
        [Line::heading(&prepared.title(album))]
            .into_iter()
            .chain(songs)
    });
    kept.chain(left_out).chain(albums).collect()
}

fn summary_lines(prepared: &Prepared, summary: &run::Summary) -> Vec<Line> {
    let title = |album: usize| prepared.title(&prepared.albums()[album]);
    let failures = summary.failures.iter();
    let failures =
        failures.map(|(album, error)| Line::warning("Failed", Path::new(&title(*album)), error));
    let converted = summary.imported.iter();
    let converted = converted.map(|&album| Line::new("Converted", Path::new(&title(album)), ""));
    failures.chain(converted).collect()
}

fn summary_text(summary: &run::Summary) -> String {
    let mut text = format!("Converted {}.", count(summary.imported.len(), "album"));
    if !summary.failures.is_empty() {
        let failed = count(summary.failures.len(), "album");
        text.push_str(&format!(
            " {failed} didn't work, and nothing changed for them."
        ));
    }
    if summary.cancelled {
        text.push_str(" Stopped early.");
    }
    if !summary.imported.is_empty() {
        text.push_str(" The old files are in the trash.");
    }
    text
}

impl MainWindow {
    /// The buttons for an album that has songs in another format.
    pub fn render_convert_buttons(&self, album: usize, cx: &Context<Self>) -> [Button; 2] {
        [
            Button::new("convert-album")
                .label("Convert this album")
                .primary()
                .disabled(self.is_busy())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let tracks = this.library.albums()[album].tracks.clone();
                    let tracks = this.library.tracks()[tracks].iter();
                    let paths = tracks.map(|track| track.track.path.clone());
                    this.plan_convert(Some(paths.collect()), cx);
                })),
            Button::new("convert-all")
                .label("Convert everything")
                .outline()
                .disabled(self.is_busy())
                .on_click(cx.listener(|this, _, _, cx| this.plan_convert(None, cx))),
        ]
    }

    fn plan_convert(&mut self, wanted: Option<HashSet<PathBuf>>, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        if self.editing.is_open() {
            self.editing.error = Some("Write or cancel this first".into());
            self.show(Page::Edit, cx);
            return;
        }
        // An older plan would keep the library locked.
        self.convert = Convert::default();
        let running = self.engine.plan_convert(wanted);
        self.convert.go_to(Step::Planning(running, None));
        self.watch_convert(cx);
    }

    fn run_convert(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        match std::mem::take(&mut self.convert.step) {
            Step::Planned(prepared) => {
                self.convert.go_to(Step::Running {
                    running: prepared.run(),
                    newest: None,
                    prepared,
                });
                self.watch_convert(cx);
            }
            step => self.convert.step = step,
        }
    }

    fn watch_convert(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let is_running = this.update(cx, |this, cx| {
                    let is_running = this.convert.check();
                    if !is_running {
                        // Both a plan and a run change what the index says.
                        this.load(cx);
                    }
                    cx.notify();
                    is_running
                });
                if !matches!(is_running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub fn render_convert(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut details: Vec<SharedString> = Vec::new();
        let text: SharedString = match &self.convert.step {
            Step::Start => "".into(),
            Step::Planning(_, Some(scan::Event::Listing { files })) => {
                format!("Found {}", count(*files, "file")).into()
            }
            Step::Planning(_, Some(scan::Event::Reading { done, total, .. })) => {
                format!("Read {done} of {}", count(*total, "file")).into()
            }
            Step::Planned(prepared) => {
                let totals = prepared.totals();
                if totals.waiting > 0 {
                    let waiting = count(totals.waiting, "more album");
                    details.push(
                        format!(
                            "There isn't enough space for {waiting}. Empty the trash, and \
                             convert again."
                        )
                        .into(),
                    );
                }
                if totals.albums == 0 {
                    "Nothing to convert".into()
                } else {
                    format!("{totals}. The old files go to the trash.").into()
                }
            }
            Step::Running {
                newest: Some(run::Event::Prepared { done, total, .. }),
                ..
            } => format!("{done} of {}", count(*total, "song")).into(),
            Step::Running {
                newest: Some(run::Event::MovingIn { album }),
                prepared,
                ..
            } => {
                let title = prepared.title(&prepared.albums()[*album]);
                format!("Moving into the library: {title}").into()
            }
            Step::Planning(_, None) | Step::Running { .. } => "Starting".into(),
            Step::Done(text) => text.clone(),
            Step::Failed(error) => {
                details.push(error.clone());
                "That didn't work".into()
            }
        };
        let top = v_flex()
            .flex_none()
            .px_7()
            .py_5()
            .gap_3()
            .child(
                div()
                    .id("convert-status")
                    .test_support()
                    .aria_label(text.clone())
                    .font_medium()
                    .child(text),
            )
            .children(details.into_iter().map(|details| {
                div()
                    .id("convert-details")
                    .test_support()
                    .aria_label(details.clone())
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(details)
            }))
            .children(self.render_convert_progress())
            .child(self.render_convert_steps(cx));
        v_flex()
            .size_full()
            .child(top)
            .when(!self.convert.lines.is_empty(), |page| {
                let lines = &self.convert.lines;
                page.child(lines.render("convert-line", |this| &this.convert.lines, cx))
            })
            .into_any_element()
    }

    fn render_convert_progress(&self) -> Option<Progress> {
        let part = match &self.convert.step {
            Step::Planning(_, Some(scan::Event::Reading { done, total, .. }))
            | Step::Running {
                newest: Some(run::Event::Prepared { done, total, .. }),
                ..
            } => Some((*done, *total)),
            Step::Planning(..) | Step::Running { .. } => None,
            _ => return None,
        };
        let value = part.map_or(0., |(done, total)| done as f32 / total as f32 * 100.);
        Some(
            Progress::new("convert-progress")
                .loading(part.is_none())
                .value(value),
        )
    }

    fn render_convert_steps(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let back = |label: &'static str| {
            Button::new("close-convert")
                .label(label)
                .outline()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.convert = Convert::default();
                    cx.notify();
                }))
        };
        let buttons = h_flex().gap_2();
        match &self.convert.step {
            Step::Planned(prepared) if !prepared.albums().is_empty() => buttons
                .child(
                    Button::new("run-convert")
                        .label("Convert")
                        .primary()
                        .disabled(self.is_busy())
                        .on_click(cx.listener(|this, _, _, cx| this.run_convert(cx))),
                )
                .child(back("Not now")),
            Step::Planning(..) | Step::Running { .. } => buttons.child(
                Button::new("cancel-convert")
                    .label("Cancel")
                    .outline()
                    .on_click(cx.listener(|this, _, _, _| match &this.convert.step {
                        Step::Planning(running, _) => running.cancel(),
                        Step::Running { running, .. } => running.cancel(),
                        _ => {}
                    })),
            ),
            _ => buttons.child(back("Back to the list")),
        }
    }
}
