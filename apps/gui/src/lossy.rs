//! The page that updates the lossy copy.

use std::ops::Range;
use std::sync::mpsc::TryRecvError;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, SharedString, TestSupportExt, UniformListScrollHandle, div, px,
    uniform_list,
};
use recension_engine::Running;
use recension_engine::core::text::{count, printable};
use recension_engine::lossy::{Prepared, run};
use recension_engine::scan;

use crate::main_window::{MainWindow, POLL};
use crate::sentence;

/// What the page is doing.
#[derive(Default)]
pub enum Step {
    #[default]
    Start,
    Planning(Running<scan::Event, Option<Prepared>>, Option<scan::Event>),
    Planned {
        prepared: Box<Prepared>,
        /// Whether the user said yes, but something looks wrong.
        is_asking_again: bool,
    },
    Running(Running<run::Event, run::Summary>, Option<run::Event>),
    Done(run::Summary),
    Failed(SharedString),
}

/// The page and its list.
#[derive(Default)]
pub struct Lossy {
    pub step: Step,
    /// What the list says.
    lines: Vec<Line>,
    scroll: UniformListScrollHandle,
}

#[derive(Clone)]
struct Line {
    what: SharedString,
    file: SharedString,
    details: SharedString,
    /// Whether this needs attention.
    is_warning: bool,
}

impl Line {
    fn new(what: &'static str, file: &std::path::Path, details: &str) -> Self {
        Self {
            what: what.into(),
            file: printable(&file.to_string_lossy()).into(),
            details: printable(details).into(),
            is_warning: false,
        }
    }

    fn warning(what: &'static str, file: &std::path::Path, details: &str) -> Self {
        Self {
            is_warning: true,
            ..Self::new(what, file, details)
        }
    }
}

impl Lossy {
    /// Whether it's using the library or the copy.
    pub const fn is_busy(&self) -> bool {
        matches!(self.step, Step::Planning(..) | Step::Running(..))
    }

    /// Goes to the next step, and fills the list.
    fn go_to(&mut self, step: Step) {
        self.lines = match &step {
            Step::Planned { prepared, .. } => plan_lines(prepared),
            Step::Done(summary) => summary_lines(summary),
            _ => Vec::new(),
        };
        self.step = step;
        self.scroll = UniformListScrollHandle::new();
    }

    /// Returns whether it's still going.
    fn check(&mut self) -> bool {
        let next = match &mut self.step {
            Step::Planning(running, newest) => {
                if is_running(running, newest) {
                    return true;
                }
                let Step::Planning(running, _) = std::mem::take(&mut self.step) else {
                    return false;
                };
                match running.finish() {
                    Ok(Some(prepared)) => Step::Planned {
                        prepared: Box::new(prepared),
                        is_asking_again: false,
                    },
                    Ok(None) => Step::Start,
                    Err(error) => Step::Failed(sentence(&error.to_string()).into()),
                }
            }
            Step::Running(running, newest) => {
                if is_running(running, newest) {
                    return true;
                }
                let Step::Running(running, _) = std::mem::take(&mut self.step) else {
                    return false;
                };
                match running.finish() {
                    Ok(summary) => Step::Done(summary),
                    Err(error) => Step::Failed(sentence(&error.to_string()).into()),
                }
            }
            _ => return false,
        };
        self.go_to(next);
        false
    }
}

/// Keeps the newest event.
fn is_running<E, T>(running: &Running<E, T>, newest: &mut Option<E>) -> bool {
    loop {
        match running.events().try_recv() {
            Ok(event) => *newest = Some(event),
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => return false,
        }
    }
}

/// What needs attention comes first.
fn plan_lines(prepared: &Prepared) -> Vec<Line> {
    let plan = prepared.plan();
    let notes = plan
        .notes
        .iter()
        .map(|(file, note)| Line::warning("Note", file, &note.to_string()));
    let in_the_way = plan
        .actions
        .iter()
        .filter_map(|action| action.trashes_existing())
        .map(|file| Line::warning("Trash", file, "it's in the way"));
    let (removals, others): (Vec<_>, Vec<_>) =
        plan.actions.iter().partition(|action| action.is_removal());
    let actions = removals.into_iter().chain(others).map(|action| {
        let (verb, file, details) = action.describe();
        let line = if action.is_removal() {
            Line::warning
        } else {
            Line::new
        };
        line(capitalized(verb), file, &details)
    });
    notes.chain(in_the_way).chain(actions).collect()
}

fn capitalized(verb: &'static str) -> &'static str {
    match verb {
        "move" => "Move",
        "copy" => "Copy",
        "encode" => "Encode",
        "delete" => "Delete",
        "trash" => "Trash",
        verb => verb,
    }
}

fn summary_lines(summary: &run::Summary) -> Vec<Line> {
    let failures = summary
        .failures
        .iter()
        .map(|(file, error)| Line::warning("Failed", file, error));
    let without_picture = summary
        .without_picture
        .iter()
        .map(|(file, error)| Line::warning("No cover", file, error));
    let trashed = summary.trashed.iter().map(|(file, reason)| {
        let reason = reason.map_or("because something failed".into(), |r| r.to_string());
        Line::new("Trashed", file, &reason)
    });
    failures.chain(without_picture).chain(trashed).collect()
}

impl MainWindow {
    fn plan_lossy(&mut self, cx: &mut Context<Self>) {
        if self.scan.is_some() || self.lossy.is_busy() {
            return;
        }
        // An older plan would keep the copy locked.
        self.lossy.go_to(Step::Start);
        let running = self.engine.plan_lossy();
        self.lossy.go_to(Step::Planning(running, None));
        self.watch_lossy(cx);
    }

    fn run_lossy(&mut self, cx: &mut Context<Self>) {
        match std::mem::take(&mut self.lossy.step) {
            Step::Planned {
                prepared,
                is_asking_again: false,
            } if !prepared.doubts().is_empty() => {
                self.lossy.step = Step::Planned {
                    prepared,
                    is_asking_again: true,
                };
            }
            Step::Planned { prepared, .. } => {
                self.lossy.go_to(Step::Running(prepared.run(), None));
                self.watch_lossy(cx);
            }
            step => self.lossy.step = step,
        }
        cx.notify();
    }

    fn watch_lossy(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let is_running = this.update(cx, |this, cx| {
                    let was_planning = matches!(this.lossy.step, Step::Planning(..));
                    let is_running = this.lossy.check();
                    if was_planning && !is_running {
                        // It has scanned the library.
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

    pub fn render_lossy(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let page = v_flex().id("lossy-page").test_support().size_full();
        if self.engine.config().lossy_copy.is_none() {
            return page
                .px_7()
                .pt_6()
                .gap_3()
                .child(div().text_color(muted).child(
                    "Songs become Opus files and covers become AVIF files, small enough \
                     for a phone. Choose an empty folder for them, which has to exist.",
                ))
                .child(div().w(px(520.)).child(self.lossy_folder.clone()))
                .into_any_element();
        }

        let (text, details): (SharedString, Vec<SharedString>) = match &self.lossy.step {
            Step::Start => (
                "See what has changed since the last time. Nothing happens until you say so."
                    .into(),
                Vec::new(),
            ),
            Step::Planning(_, newest) => (
                match newest {
                    None => "Starting".into(),
                    Some(scan::Event::Listing { files }) => {
                        format!("Found {}", count(*files, "file")).into()
                    }
                    Some(scan::Event::Reading { done, total, .. }) => {
                        format!("Read {done} of {}", count(*total, "file")).into()
                    }
                },
                Vec::new(),
            ),
            Step::Planned { prepared, .. } => {
                let plan = prepared.plan();
                let text = if plan.actions.is_empty() {
                    "Up to date".into()
                } else {
                    plan.to_string().into()
                };
                let doubts = prepared.doubts().into_iter().map(|doubt| doubt.to_string());
                let warnings = prepared.scan().warnings().into_iter().chain(doubts);
                (text, warnings.map(Into::into).collect())
            }
            Step::Running(_, None) => ("Starting".into(), Vec::new()),
            Step::Running(_, Some(event)) => (
                format!("{} of {}", event.done, count(event.total, "file")).into(),
                Vec::new(),
            ),
            Step::Done(summary) => {
                let text = sentence(&summary.to_string()).into();
                let next = if summary.cancelled {
                    Some("Stopped early. The next update continues.")
                } else if summary.failures.is_empty() {
                    None
                } else {
                    Some("The next update tries again what failed.")
                };
                (text, next.into_iter().map(Into::into).collect())
            }
            Step::Failed(error) => ("That didn't work".into(), vec![error.clone()]),
        };
        let top = v_flex()
            .flex_none()
            .px_7()
            .py_5()
            .gap_3()
            .child(
                div()
                    .id("lossy-status")
                    .test_support()
                    .aria_label(text.clone())
                    .font_medium()
                    .child(text),
            )
            .children(details.into_iter().enumerate().map(|(index, details)| {
                div()
                    .id(("lossy-details", index))
                    .test_support()
                    .aria_label(details.clone())
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(details)
            }))
            .children(self.render_lossy_progress())
            .child(self.render_lossy_buttons(cx));
        page.child(top)
            .when(!self.lossy.lines.is_empty(), |page| {
                page.child(self.render_lossy_lines(cx))
            })
            .into_any_element()
    }

    fn render_lossy_progress(&self) -> Option<Progress> {
        let part = match &self.lossy.step {
            Step::Planning(_, Some(scan::Event::Reading { done, total, .. })) => {
                Some((*done, *total))
            }
            Step::Running(_, Some(event)) => Some((event.done, event.total)),
            Step::Planning(..) | Step::Running(..) => None,
            _ => return None,
        };
        let value = part.map_or(0., |(done, total)| done as f32 / total as f32 * 100.);
        Some(
            Progress::new("lossy-progress")
                .loading(part.is_none())
                .value(value),
        )
    }

    fn render_lossy_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let buttons = h_flex().gap_2();
        let plan = |label: &'static str| {
            Button::new("plan-lossy")
                .label(label)
                .disabled(self.scan.is_some())
                .on_click(cx.listener(|this, _, _, cx| this.plan_lossy(cx)))
        };
        match &self.lossy.step {
            Step::Start => buttons.child(plan("Look for changes").primary()),
            Step::Done(_) | Step::Failed(_) => buttons.child(plan("Look for changes").outline()),
            Step::Planned { prepared, .. } if prepared.plan().actions.is_empty() => {
                buttons.child(plan("Look again").outline())
            }
            Step::Planned {
                is_asking_again, ..
            } => {
                let run = Button::new("run-lossy")
                    .on_click(cx.listener(|this, _, _, cx| this.run_lossy(cx)));
                let run = if *is_asking_again {
                    run.label("Yes, I'm sure").danger()
                } else {
                    run.label("Update the copy").primary()
                };
                buttons.child(run).child(
                    Button::new("drop-lossy")
                        .label("Not now")
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.lossy.go_to(Step::Start);
                            cx.notify();
                        })),
                )
            }
            Step::Planning(..) | Step::Running(..) => buttons.child(
                Button::new("cancel-lossy")
                    .label("Cancel")
                    .outline()
                    .on_click(cx.listener(|this, _, _, _| match &this.lossy.step {
                        Step::Planning(running, _) => running.cancel(),
                        Step::Running(running, _) => running.cancel(),
                        _ => {}
                    })),
            ),
        }
    }

    fn render_lossy_lines(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows = cx.processor(|this, range: Range<usize>, _, cx| {
            let theme = cx.theme();
            let (muted, warning) = (theme.muted_foreground, theme.warning);
            let rows = this.lossy.lines[range.clone()].iter().zip(range);
            let rows = rows.map(|(line, index)| {
                let label = format!("{} {} {}", line.what, line.file, line.details);
                h_flex()
                    .id(("lossy-line", index))
                    .test_support()
                    .aria_label(SharedString::from(label))
                    .w_full()
                    .h(px(28.))
                    .px_7()
                    .gap_3()
                    .text_sm()
                    .child(
                        div()
                            .w(px(72.))
                            .flex_none()
                            .text_color(if line.is_warning { warning } else { muted })
                            .child(line.what.clone()),
                    )
                    .child(div().min_w_0().truncate().child(line.file.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(line.details.clone()),
                    )
            });
            rows.collect::<Vec<_>>()
        });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                uniform_list("lossy-lines", self.lossy.lines.len(), rows)
                    .track_scroll(&self.lossy.scroll)
                    .size_full(),
            )
            .vertical_scrollbar(&self.lossy.scroll)
    }
}
