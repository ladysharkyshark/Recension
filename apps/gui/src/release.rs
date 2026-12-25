//! Finds MusicBrainz releases for albums, and lets someone change them.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, ElementId, Entity, SharedString, Stateful, Subscription,
    TestSupportExt, Window, div, px,
};
use recension_engine::Running;
use recension_engine::config::Change;
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::text::{count, duration, printable};
use recension_engine::matching::releases::Files;
use recension_engine::matching::releases::pick::{Candidate, IdDoubt, Verdict};
use recension_engine::matching::releases::preview::{self, Gap, Line};
use recension_engine::matching::releases::release::Release;
use recension_engine::matching::{Event, Matched, Pick, Summary};

use crate::info::Selected;
use crate::list::List;
use crate::lossy::is_running;
use crate::main_window::{MainWindow, POLL};
use crate::problems::badge;
use crate::rows::names;
use crate::sentence;
use crate::sidebar::Page;

/// Lengths that are further apart than this deserve attention.
const FAR_APART: Duration = Duration::from_secs(3);

/// What the page for one album is doing.
#[derive(Default)]
enum Step {
    #[default]
    Start,
    Searching(Running<Event, Matched>, Option<Event>),
    Found(Box<Matched>),
    Failed(SharedString),
}

/// Looks for the releases of all albums that have none.
pub struct Finding {
    pub running: Running<Event, Summary>,
    pub newest: Option<Event>,
}

/// The page for one album, and what we know about all of them.
pub struct Releases {
    /// The releases that aren't in the files yet, by the album's position.
    pub picks: HashMap<usize, Pick>,
    pub finding: Option<Finding>,
    /// Which album the page is about.
    pub album: Option<usize>,
    step: Step,
    /// The position of the selected edition.
    edition: usize,
    /// Where to go afterwards.
    back: Page,
    editions: List,
    /// A search, or a link.
    text: Entity<InputState>,
    /// The setting for the countries.
    countries: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

impl Releases {
    pub fn new(countries: &[String], window: &mut Window, cx: &mut Context<MainWindow>) -> Self {
        let text = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search, or paste a MusicBrainz link")
        });
        let countries = countries.join(", ");
        let countries = cx.new(|cx| InputState::new(window, cx).default_value(countries));
        let subscriptions = [
            cx.subscribe(&text, |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.look_up_release(cx);
                }
            }),
            cx.subscribe_in(&countries, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.save_countries(window, cx);
                }
            }),
        ];
        Self {
            picks: HashMap::new(),
            finding: None,
            album: None,
            step: Step::Start,
            edition: 0,
            back: Page::default(),
            editions: List::new("editions", px(300.), cx),
            text,
            countries,
            _subscriptions: subscriptions,
        }
    }

    /// Stops whatever the page is doing.
    pub fn leave(&mut self) {
        self.step = Step::Start;
    }

    #[cfg(test)]
    pub const fn is_searching(&self) -> bool {
        matches!(self.step, Step::Searching(..)) || self.finding.is_some()
    }

    fn found(&self) -> Option<(&Matched, &Candidate)> {
        let Step::Found(matched) = &self.step else {
            return None;
        };
        let candidate = matched.matches.candidates.get(self.edition)?;
        Some((matched, candidate))
    }
}

impl MainWindow {
    /// Goes to the page where the release of an album can be changed.
    pub fn change_release(&mut self, album: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.releases.back = self.page;
        self.releases.album = Some(album);
        let text = self.releases.text.clone();
        text.update(cx, |text, cx| text.set_value("", window, cx));
        self.show(Page::Release, cx);
        self.search_release(cx);
    }

    fn search_release(&mut self, cx: &mut Context<Self>) {
        let Some(album) = self.releases.album else {
            return;
        };
        let running = self.engine.match_album(&self.library, album, false);
        self.watch_release(running, cx);
    }

    fn look_up_release(&mut self, cx: &mut Context<Self>) {
        let text = self.releases.text.read(cx).value().trim().to_owned();
        let Some(album) = self.releases.album else {
            return;
        };
        if text.is_empty() {
            self.search_release(cx);
        } else {
            let running = self.engine.look_up(&self.library, album, text);
            self.watch_release(running, cx);
        }
    }

    fn watch_release(&mut self, running: Running<Event, Matched>, cx: &mut Context<Self>) {
        // This also stops the previous one, and its loop goes on with this one.
        let has_loop = matches!(self.releases.step, Step::Searching(..));
        self.releases.step = Step::Searching(running, None);
        cx.notify();
        if has_loop {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if !matches!(this.update(cx, Self::check_release), Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Returns whether it's still searching.
    fn check_release(&mut self, cx: &mut Context<Self>) -> bool {
        let releases = &mut self.releases;
        let Step::Searching(running, newest) = &mut releases.step else {
            return false;
        };
        if is_running(running, newest) {
            return true;
        }
        let Step::Searching(running, _) = std::mem::take(&mut releases.step) else {
            return false;
        };
        releases.step = match running.finish() {
            Ok(matched) => Step::Found(Box::new(matched)),
            Err(error) => Step::Failed(sentence(&error.to_string()).into()),
        };
        releases.edition = 0;
        releases.editions.show(0);
        self.load_picks(cx);
        cx.notify();
        false
    }

    /// Gets the releases from the index, without blocking the window.
    fn load_picks(&self, cx: &mut Context<Self>) {
        let (engine, library) = (self.engine.clone(), Arc::clone(&self.library));
        let picks = {
            let library = Arc::clone(&library);
            cx.background_spawn(async move { engine.picks(&library) })
        };
        cx.spawn(async move |this, cx| {
            let picks = picks.await;
            let _ = this.update(cx, |this, cx| {
                match picks {
                    // Otherwise it's about to get them for the new one.
                    Ok(picks) if Arc::ptr_eq(&library, &this.library) => {
                        this.releases.picks = picks;
                    }
                    Ok(_) => {}
                    Err(error) => this.show_error(error.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Remembers the release. Returns whether that worked.
    fn keep_release(&mut self, album: usize, release: Release, cx: &mut Context<Self>) -> bool {
        match self.engine.keep_release(&self.library, album, release) {
            Ok(()) => {
                self.load_picks(cx);
                true
            }
            Err(error) => {
                self.show_error(error.to_string().into());
                cx.notify();
                false
            }
        }
    }

    /// Remembers the release, and maybe goes on with writing its tags.
    fn use_release(&mut self, writes_tags: bool, cx: &mut Context<Self>) {
        let release = self.releases.found().map(|(_, it)| it.release.clone());
        if let (Some(album), Some(release)) = (self.releases.album, release)
            && self.keep_release(album, release, cx)
        {
            self.show(self.releases.back, cx);
            if writes_tags {
                self.fix_albums(&[album], &[ProblemKind::MusicBrainz], cx);
            }
        }
    }

    fn forget_release(&mut self, cx: &mut Context<Self>) {
        let Some(album) = self.releases.album else {
            return;
        };
        match self.engine.forget_release(&self.library, album) {
            Ok(()) => self.search_release(cx),
            Err(error) => self.show_error(error.to_string().into()),
        }
        cx.notify();
    }

    fn find_releases(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        self.clear_message();
        self.releases.finding = Some(Finding {
            running: self.engine.match_missing(false),
            newest: None,
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if !matches!(this.update(cx, Self::check_finding), Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Returns whether it's still going.
    fn check_finding(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(finding) = &mut self.releases.finding else {
            return false;
        };
        cx.notify();
        if is_running(&finding.running, &mut finding.newest) {
            return true;
        }
        if let Some(finding) = self.releases.finding.take() {
            match finding.running.finish() {
                Ok(summary) => {
                    let searched = count(summary.searched, "album");
                    let text = if summary.cancelled {
                        format!("Stopped early, after searching for {searched}")
                    } else {
                        format!("Searched for {searched}")
                    };
                    let failures = summary.failures.iter();
                    let failures = failures.map(|(title, error)| {
                        printable(&format!("Skipped {title}: {error}")).into()
                    });
                    self.show_message(text.into(), failures.collect());
                }
                Err(error) => self.show_error(error.to_string().into()),
            }
            // Even if it failed halfway, it has saved the others.
            self.load_picks(cx);
        }
        false
    }

    fn go_to_edition(&mut self, row: usize, cx: &mut Context<Self>) {
        self.releases.edition = row;
        self.releases.editions.show(row);
        cx.notify();
    }

    /// The box and button for the toolbar.
    pub fn render_look_up(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .gap_2()
            .child(
                div().w(px(340.)).child(
                    Input::new(&self.releases.text)
                        .id("look-up")
                        .prefix(Icon::new(IconName::Search).text_color(cx.theme().muted_foreground))
                        .cleanable(true),
                ),
            )
            .child(
                Button::new("look-up-release")
                    .label("Search")
                    .outline()
                    .on_click(cx.listener(|this, _, _, cx| this.look_up_release(cx))),
            )
    }

    /// The button that looks for all releases, for the toolbar.
    pub fn render_find(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        Button::new("find-releases")
            .label("Find releases")
            .outline()
            .tooltip("Look for all albums without a release on MusicBrainz")
            .loading(self.releases.finding.is_some())
            .disabled(self.releases.finding.is_none() && self.is_busy())
            .on_click(cx.listener(|this, _, _, cx| this.find_releases(cx)))
    }

    pub fn render_release(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = v_flex().id("release-page").test_support().size_full();
        let text: SharedString = match &self.releases.step {
            Step::Start => SharedString::default(),
            Step::Searching(..) => {
                "Asking MusicBrainz. It's often busy, so this can take a while.".into()
            }
            Step::Failed(error) => error.clone(),
            Step::Found(matched) if matched.matches.candidates.is_empty() => {
                "Nothing found. Search with other words, or paste a link.".into()
            }
            Step::Found(matched) if is_from_link(matched) => match matched.matches.verdict {
                Verdict::Kept(Some(IdDoubt::Tracks)) => {
                    "This is from your link, but its tracks don't fit the files"
                }
                Verdict::Kept(Some(IdDoubt::Better(_))) => {
                    "This is from your link, but another edition fits better"
                }
                _ => "This is from your link",
            }
            .into(),
            Step::Found(matched) => verdict(matched.matches.verdict, matched.is_chosen).into(),
        };
        let is_failure = matches!(self.releases.step, Step::Failed(_));
        let title = self.releases.album.map(|album| {
            let (title, artist) = names(&self.library.albums()[album]);
            printable(&format!("{title} by {artist}"))
        });
        let status = h_flex()
            .flex_none()
            .min_h(px(44.))
            .px_6()
            .gap_3()
            .text_sm()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().font_medium().children(title))
            .child(
                div()
                    .id("release-status")
                    .test_support()
                    .aria_label(text.clone())
                    .text_color(if is_failure {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(text),
            );
        let found = self.releases.found();
        let content = found.map(|(matched, candidate)| {
            h_flex()
                .flex_1()
                .min_h_0()
                .items_start()
                .child(self.releases.editions.render(
                    matched.matches.candidates.len(),
                    Some(self.releases.edition),
                    Self::go_to_edition,
                    Self::render_edition,
                    cx,
                ))
                .child(
                    div().flex_1().min_w_0().h_full().child(
                        div()
                            .size_full()
                            .child(render_candidate(&matched.files, candidate, cx))
                            .overflow_y_scrollbar(),
                    ),
                )
        });
        let can_undo = matches!(&self.releases.step, Step::Found(matched) if matched.is_chosen);
        let buttons = h_flex()
            .flex_none()
            .h(px(64.))
            .px_6()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("write-release")
                    .label("Use its tags")
                    .primary()
                    .disabled(found.is_none() || self.is_busy())
                    .on_click(cx.listener(|this, _, _, cx| this.use_release(true, cx))),
            )
            .child(
                Button::new("use-release")
                    .label("Only remember it")
                    .outline()
                    .disabled(found.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.use_release(false, cx))),
            )
            .child(
                Button::new("leave-release")
                    .label("Cancel")
                    .outline()
                    .on_click(cx.listener(|this, _, _, cx| this.show(this.releases.back, cx))),
            )
            .when(can_undo, |buttons| {
                buttons.child(
                    Button::new("forget-release")
                        .label("Forget my choice")
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| this.forget_release(cx))),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("You'll see every change before anything is written."),
            );
        page.child(status)
            .child(content.unwrap_or_else(|| div().flex_1()))
            .child(buttons)
            .into_any_element()
    }

    /// One line in the list of editions.
    fn render_edition(&self, row: usize, _: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let Step::Found(matched) = &self.releases.step else {
            return div().id(("edition", row));
        };
        let release = &matched.matches.candidates[row].release;
        let label = if matched.files.release.as_ref() == Some(&release.id) {
            Some("In your files")
        } else if row > 0 || matched.matches.verdict == Verdict::NoMatch {
            None
        } else if matched.is_chosen {
            Some("Your choice")
        } else if is_from_link(matched) {
            Some("Your link")
        } else {
            Some("Best match")
        };
        edition_row(row, release, label, cx)
    }

    /// The release of an album on the page with those that have none.
    pub fn render_pick(&self, album: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pick = self.releases.picks.get(&album);
        let release = pick.and_then(|pick| Some((pick, pick.release.clone()?)));
        let to_confirm = release
            .as_ref()
            .filter(|(pick, _)| !pick.is_chosen && pick.verdict.needs_attention())
            .map(|(_, release)| release.clone());
        let (first, second) = match (&release, pick) {
            (Some((pick, release)), _) => (
                printable(&release.details()),
                verdict(pick.verdict, pick.is_chosen),
            ),
            (None, Some(_)) => ("Nothing found".to_owned(), String::new()),
            (None, None) => ("Not searched yet".to_owned(), String::new()),
        };
        let has_release = release.is_some();
        let names = release
            .map(|(_, release)| printable(&format!("{} by {}", release.title, release.artist)));
        v_flex()
            .mt_5()
            .gap_1()
            .text_sm()
            .child(div().font_semibold().child("Release"))
            .children(names)
            .child(
                div()
                    .id("pick")
                    .test_support()
                    .aria_label(first.clone())
                    .child(first),
            )
            .child(
                div()
                    .id("pick-verdict")
                    .test_support()
                    .aria_label(second.clone())
                    .text_color(cx.theme().muted_foreground)
                    .child(second),
            )
            .child(
                h_flex()
                    .mt_2()
                    .gap_2()
                    .children(to_confirm.map(|release| {
                        Button::new("confirm-release")
                            .label("Yes, that's it")
                            .primary()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.keep_release(album, release.clone(), cx) {
                                    this.go_to_next_in_queue(cx);
                                }
                            }))
                    }))
                    .child(
                        Button::new("change-release")
                            .label(if has_release {
                                "Change the release"
                            } else {
                                "Find the release"
                            })
                            .outline()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.selected = Some(Selected::Album(album));
                                this.change_release(album, window, cx);
                            })),
                    ),
            )
    }

    /// Whether an album in the list has a release already.
    pub fn render_pick_label(&self, album: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let pick = self.releases.picks.get(&album)?;
        let muted = |text: &'static str| {
            div()
                .flex_none()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .into_any_element()
        };
        Some(if pick.release.is_none() {
            muted("Not found")
        } else if pick.is_chosen {
            muted("Chosen")
        } else if pick.verdict.needs_attention() {
            badge("Check", cx)
        } else {
            muted("Found")
        })
    }

    fn save_countries(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.releases.countries.read(cx).value();
        let codes = text.split([',', ' ']).filter(|code| !code.is_empty());
        let codes: Vec<_> = codes.map(str::to_ascii_uppercase).collect();
        if codes != self.engine.config().countries {
            self.change_setting(&Change::Countries(codes), window, cx);
        }
    }

    pub fn render_countries(&self) -> impl IntoElement + use<> {
        Input::new(&self.releases.countries).id("countries")
    }
}

/// A release in a list.
pub fn edition_row(
    row: usize,
    release: &Release,
    label: Option<&'static str>,
    cx: &Context<MainWindow>,
) -> Stateful<Div> {
    let when = [
        release.date.clone().unwrap_or_default(),
        release.countries.join(" "),
    ];
    let when: Vec<_> = when.into_iter().filter(|text| !text.is_empty()).collect();
    let when = if when.is_empty() {
        "No date".to_owned()
    } else {
        when.join(", ")
    };
    let labels = release.labels.iter().filter_map(|label| label.name.clone());
    let below: Vec<_> = std::iter::once(release.formats()).chain(labels).collect();
    let below = printable(&below.join(", "));
    let muted = cx.theme().muted_foreground;
    h_flex()
        .id(("edition", row))
        .aria_label(printable(&release.details()))
        .h(px(76.))
        .px_4()
        .gap_2()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .truncate()
                        .child(printable(&when)),
                )
                .child(div().text_xs().text_color(muted).truncate().child(below))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .truncate()
                        .child(printable(&release.title)),
                ),
        )
        .children(label.map(|label| div().flex_none().text_xs().child(label)))
}

/// Everything about one release, compared with the files.
pub fn render_candidate(
    files: &Files,
    candidate: &Candidate,
    cx: &Context<MainWindow>,
) -> impl IntoElement + use<> {
    let Candidate {
        release,
        comparison,
    } = candidate;
    let muted = cx.theme().muted_foreground;
    let reasons = comparison.reasons().into_iter().enumerate();
    let reasons = reasons.map(|(index, reason)| {
        let text = sentence(&reason.to_string());
        let (icon, color) = if reason.is_against() {
            (IconName::TriangleAlert, cx.theme().warning)
        } else {
            (IconName::Check, muted)
        };
        h_flex()
            .id(("reason", index))
            .test_support()
            .aria_label(text.clone())
            .gap_1()
            .child(Icon::new(icon).text_color(color))
            .child(text)
    });
    let changes = preview::tag_changes(files, release);
    let lines = preview::lines(files, release, comparison);
    let url = release.url();
    v_flex()
        .p_6()
        .gap_1()
        .text_sm()
        .child(
            Label::new(printable(&release.title))
                .id("edition-title")
                .selectable(true)
                .text_2xl()
                .line_height(px(32.))
                .font_semibold(),
        )
        .child(printable(&release.artist))
        .child(div().text_color(muted).child(printable(&release.details())))
        .child(
            h_flex()
                .mt_2()
                .flex_wrap()
                .gap_x_4()
                .gap_y_1()
                .children(reasons),
        )
        .child(
            h_flex().mt_2().child(
                Button::new("open-release")
                    .label("Open on MusicBrainz")
                    .outline()
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            ),
        )
        .child(heading("Tracks"))
        .children(
            lines
                .iter()
                .enumerate()
                .map(|(index, line)| render_line(index, line, cx)),
        )
        .child(heading("Tags that would change"))
        .children(changes.iter().map(|change| {
            let (name, now) = (change.name, change.now.as_deref());
            render_change(name.into(), name.into(), now, &change.after, cx)
        }))
}

pub fn heading(text: &'static str) -> impl IntoElement {
    div().mt_5().mb_1().font_semibold().child(text)
}

fn render_line(index: usize, line: &Line, cx: &Context<MainWindow>) -> impl IntoElement + use<> {
    let (muted, warning) = (cx.theme().muted_foreground, cx.theme().warning);
    let (note, is_warning) = match (line.gap, line.difference) {
        (Some(Gap::NoFile), _) => ("No file".to_owned(), true),
        (Some(Gap::NoTrack), _) => ("Not on this release".to_owned(), true),
        (None, None) => ("Unknown length".to_owned(), false),
        (None, Some(difference)) => (
            format!("{:.1} s apart", difference.as_secs_f64()),
            difference > FAR_APART,
        ),
    };
    let title = printable(&line.title);
    let other = line.other_title.as_deref().map(printable);
    h_flex()
        .id(("release-track", index))
        .test_support()
        .aria_label(format!("{title}, {note}"))
        .min_h(px(32.))
        .gap_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .w(px(40.))
                .flex_none()
                .text_color(muted)
                .children(line.position.clone()),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(title))
                .children(other.map(|other| {
                    div()
                        .text_xs()
                        .text_color(muted)
                        .truncate()
                        .child(format!("Your file says {other}"))
                })),
        )
        .child(
            div()
                .flex_none()
                .text_color(muted)
                .children(line.length.map(duration)),
        )
        .child(
            h_flex()
                .w(px(130.))
                .flex_none()
                .justify_end()
                .text_color(if is_warning { warning } else { muted })
                .child(note),
        )
}

/// A tag before and after.
pub fn render_change(
    id: ElementId,
    name: SharedString,
    now: Option<&str>,
    after: &str,
    cx: &Context<MainWindow>,
) -> impl ParentElement + IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let now = now.map(printable);
    h_flex()
        .id(id)
        .test_support()
        .aria_label(printable(after))
        .min_h(px(32.))
        .gap_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .w(px(130.))
                .flex_none()
                .truncate()
                .text_color(muted)
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(muted)
                .child(now.unwrap_or_else(|| "Empty".to_owned())),
        )
        .child(div().flex_1().min_w_0().truncate().child(printable(after)))
}

/// Whether the first release is there because someone pasted a link to it.
fn is_from_link(matched: &Matched) -> bool {
    let first = matched.matches.candidates.first();
    matches!(matched.matches.verdict, Verdict::Kept(_))
        && !matched.is_chosen
        && first.map(|first| &first.release.id) != matched.files.release.as_ref()
}

pub fn verdict(verdict: Verdict, is_chosen: bool) -> String {
    match verdict {
        Verdict::Kept(None) if is_chosen => "Chosen by you".to_owned(),
        Verdict::Kept(None) => "This release is in your files".to_owned(),
        _ => sentence(&verdict.to_string()),
    }
}
