//! The pages that bring new music into the library.
//!
//! [`Step`] is the page. The engine's [`Import`] has everything that someone decided.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, Entity, ExternalPaths, SharedString, Stateful, Subscription,
    TestSupportExt, UniformListScrollHandle, Window, div, px, relative,
};
use recension_engine::config::Change;
use recension_engine::core::text::printable;
use recension_engine::import::run::{Event as RunEvent, Summary};
use recension_engine::import::{Album, Event, Import, Lyrics, Plan, Question, Status};
use recension_engine::{Running, covers as pictures, scan};

use crate::convert::Convert;
use crate::covers::{self, Cover};
use crate::folder::{Chosen, FolderField};
use crate::lines::Lines;
use crate::list::List;
use crate::lossy::is_running;
use crate::main_window::{MainWindow, POLL};
use crate::problems::badge;
use crate::sentence;
use crate::sidebar::Page;

mod choose;
mod matching;
mod review;
mod run;

/// The width of covers in memory, in pixels. The largest one on a page has half as
/// many, which looks sharp on most screens.
pub const PICTURE: u32 = 280;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// Choose folders, and albums in there.
    #[default]
    Choose,
    /// Find out which releases they are.
    Match,
    /// Look at the tags, and answer questions.
    Review,
    /// Look at every file.
    Plan,
    /// It's happening, or it's done.
    Run,
}

impl Step {
    const ALL: [Self; 5] = [
        Self::Choose,
        Self::Match,
        Self::Review,
        Self::Plan,
        Self::Run,
    ];

    const fn title(self) -> &'static str {
        match self {
            Self::Choose => "Choose",
            Self::Match => "Match",
            Self::Review => "Review",
            Self::Plan => "Plan",
            Self::Run => "Run",
        }
    }
}

/// What's going on in the background.
enum Work {
    Reading(Running<Event, Option<Import>>, Option<Event>),
    Finding(Running<Event, Option<Vec<Album>>>, Option<Event>),
    /// Gets everything about another release for the album at this position.
    LookingUp(usize, Running<Event, Album>),
    Importing(Running<RunEvent, Summary>, Progress),
    /// Finishes an interrupted import.
    Finishing(Running<scan::Event, Vec<(PathBuf, String)>>),
}

/// How far an import is.
#[derive(Default)]
pub struct Progress {
    /// The position of the current album.
    album: usize,
    is_moving_in: bool,
    /// How many songs are ready.
    pub done: usize,
    pub total: usize,
}

/// How an import went.
struct Done {
    text: SharedString,
    lines: Lines,
}

/// The pages, and everything we know about the new music.
pub struct Importing {
    step: Step,
    /// The folders with the new music.
    folders: Vec<PathBuf>,
    folder: Entity<FolderField>,
    import: Option<Import>,
    /// What would happen right now.
    plan: Option<Plan>,
    /// The files in it.
    files: Lines,
    done: Option<Done>,
    work: Option<Work>,
    error: Option<SharedString>,
    /// Whether an earlier import was interrupted.
    pub is_unfinished: bool,
    /// Whether finishing it didn't work.
    cannot_finish: bool,
    /// The position of the album that the page is about.
    album: usize,
    /// The albums that are found.
    found: UniformListScrollHandle,
    albums: List,
    editions: List,
    /// A search, or a link.
    text: Entity<InputState>,
    shows_new_tags: bool,
    /// The covers by the position of the album, and what they're made from.
    pictures: HashMap<usize, (Arc<Vec<u8>>, Cover)>,
    /// All versions of the lyrics of a song that had several, by the positions of its
    /// album and itself.
    versions: HashMap<(usize, usize), Vec<String>>,
    /// The setting for the names.
    template: Entity<InputState>,
    _subscriptions: [Subscription; 3],
}

impl Importing {
    pub fn new(template: &str, window: &mut Window, cx: &mut Context<MainWindow>) -> Self {
        let folder = cx.new(|cx| FolderField::new("import-folder", String::new(), window, cx));
        let text = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search, or paste a MusicBrainz link")
        });
        let template = template.to_owned();
        let template = cx.new(|cx| InputState::new(window, cx).default_value(template));
        let subscriptions = [
            cx.subscribe(&folder, |this, _, event, cx| {
                let (Chosen::Typed(path) | Chosen::Picked(path)) = event;
                this.add_to_import(vec![path.clone()], cx);
            }),
            cx.subscribe(&text, |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.look_up_import(cx);
                }
            }),
            cx.subscribe_in(&template, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.save_template(window, cx);
                }
            }),
        ];
        Self {
            step: Step::default(),
            folders: Vec::new(),
            folder,
            import: None,
            plan: None,
            files: Lines::default(),
            done: None,
            work: None,
            error: None,
            is_unfinished: false,
            cannot_finish: false,
            album: 0,
            found: UniformListScrollHandle::new(),
            albums: List::new("import-albums", px(248.), cx),
            editions: List::new("import-editions", relative(1.), cx),
            text,
            shows_new_tags: false,
            pictures: HashMap::new(),
            versions: HashMap::new(),
            template,
            _subscriptions: subscriptions,
        }
    }

    pub const fn is_busy(&self) -> bool {
        self.work.is_some()
    }

    /// For the sidebar: how far it is, or how many albums are waiting for someone.
    pub fn status(&self) -> Option<String> {
        match &self.work {
            Some(Work::Importing(_, progress)) if progress.total > 0 => {
                return Some(format!("{} %", progress.done * 100 / progress.total));
            }
            Some(_) => return Some("…".to_owned()),
            None => {}
        }
        let count = self.wanted().len();
        (count > 0).then(|| count.to_string())
    }

    /// Drops everything about the new music. The files themselves don't change.
    pub fn reset(&mut self) {
        self.step = Step::Choose;
        self.folders.clear();
        self.import = None;
        self.plan = None;
        self.files = Lines::default();
        self.done = None;
        self.error = None;
        self.album = 0;
        self.pictures.clear();
        self.versions.clear();
    }

    /// The positions of all albums that someone wants.
    fn wanted(&self) -> Vec<usize> {
        let albums = self.import.iter().flat_map(|import| &import.albums);
        let albums = albums.enumerate().filter(|(_, album)| !album.is_skipped);
        albums.map(|(position, _)| position).collect()
    }

    fn current(&self) -> Option<&Album> {
        self.import.as_ref()?.albums.get(self.album)
    }

    /// Finds out again what would happen.
    fn update_plan(&mut self) {
        let Some(import) = &self.import else {
            return;
        };
        for (position, album) in import.albums.iter().enumerate() {
            for (song, versions) in album.songs.iter().enumerate() {
                if let Lyrics::Ask(versions) = &versions.lyrics {
                    self.versions.insert((position, song), versions.clone());
                }
            }
        }
        let plan = import.plan();
        self.files = run::plan_lines(import, &plan);
        self.plan = Some(plan);
        let wanted = self.wanted();
        if !wanted.contains(&self.album) {
            self.album = wanted.first().copied().unwrap_or(0);
        }
    }
}

impl MainWindow {
    /// Reads these folders too.
    pub fn add_to_import(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.show(Page::Import, cx);
        if self.is_busy() {
            self.importing.error = Some("Something else is still running. Try again later".into());
            return;
        }
        match self.importing.step {
            Step::Choose => {}
            Step::Run => self.importing.reset(),
            Step::Match | Step::Review | Step::Plan => {
                self.importing.error =
                    Some("Finish this import first, or go back to the first step".into());
                return;
            }
        }
        let mut all = std::mem::take(&mut self.importing.folders);
        for folder in folders {
            if !all.contains(&folder) {
                all.push(folder);
            }
        }
        // This also lets go of the previous one, because there can be only one. A plan to
        // convert songs would be in the way too.
        self.importing.reset();
        self.convert = Convert::default();
        self.importing.folders.clone_from(&all);
        let running = self.engine.open_import(all);
        self.start_import_work(Work::Reading(running, None), cx);
    }

    /// Something was dropped onto the window.
    pub fn on_drop(&mut self, paths: &ExternalPaths, _: &mut Window, cx: &mut Context<Self>) {
        self.add_to_import(paths.paths().to_vec(), cx);
    }

    fn start_import_work(&mut self, work: Work, cx: &mut Context<Self>) {
        self.importing.error = None;
        cx.notify();
        let previous = self.importing.work.replace(work);
        if let Some(previous) = previous {
            // Its loop goes on with this one. It can take a moment to stop.
            cx.background_spawn(async move { drop(previous) }).detach();
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if !matches!(this.update(cx, Self::check_import), Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Returns whether it's still going.
    fn check_import(&mut self, cx: &mut Context<Self>) -> bool {
        let importing = &mut self.importing;
        let Some(work) = &mut importing.work else {
            return false;
        };
        cx.notify();
        let is_running = match work {
            Work::Reading(running, newest) => is_running(running, newest),
            Work::Finding(running, newest) => is_running(running, newest),
            Work::LookingUp(_, running) => is_running(running, &mut None),
            Work::Finishing(running) => is_running(running, &mut None),
            Work::Importing(running, progress) => progress.follow(running),
        };
        if is_running {
            return true;
        }
        let result = match importing.work.take() {
            Some(Work::Reading(running, _)) => {
                self.load(cx);
                running.finish().map(|import| {
                    if import.is_none() {
                        self.importing.folders.clear();
                    }
                    self.importing.import = import;
                })
            }
            Some(Work::Finding(running, _)) => running.finish().map(|albums| {
                if let (Some(import), Some(albums)) = (&mut importing.import, albums) {
                    import.albums = albums;
                    importing.step = Step::Match;
                }
            }),
            Some(Work::LookingUp(position, running)) => running.finish().map(|album| {
                if let Some(import) = &mut importing.import {
                    import.albums[position] = album;
                }
                importing.editions.show(0);
            }),
            Some(Work::Finishing(running)) => {
                self.load(cx);
                let result = running.finish();
                self.importing.cannot_finish = result.is_err();
                result.map(|kept| {
                    let kept = kept.first().map(|(path, error)| {
                        let path = path.display();
                        printable(&format!("Couldn't move {path} to the trash: {error}")).into()
                    });
                    self.importing.error = kept;
                })
            }
            Some(Work::Importing(running, _)) => {
                self.load(cx);
                running.finish().map(|summary| self.finish_import(&summary))
            }
            None => Ok(()),
        };
        if let Err(error) = result {
            self.importing.error = Some(sentence(&error.to_string()).into());
            if self.importing.import.is_none() {
                self.importing.folders.clear();
            }
        }
        self.importing.update_plan();
        self.load_import_pictures(cx);
        false
    }

    /// Makes the covers of the new albums small, without blocking the window.
    fn load_import_pictures(&mut self, cx: &mut Context<Self>) {
        let Some(import) = &self.importing.import else {
            return;
        };
        for (position, album) in import.albums.iter().enumerate() {
            let Some(cover) = &album.cover else {
                self.importing.pictures.remove(&position);
                continue;
            };
            let content = Arc::clone(&cover.content);
            let known = self.importing.pictures.get(&position);
            if known.is_some_and(|(known, _)| Arc::ptr_eq(known, &content)) {
                continue;
            }
            let loading = (Arc::clone(&content), Cover::Loading);
            self.importing.pictures.insert(position, loading);
            let picture = {
                let content = Arc::clone(&content);
                cx.background_spawn(async move {
                    let picture = pictures::small(&content, PICTURE).ok();
                    picture.map_or(Cover::Missing, |it| Cover::Ready(covers::prepare(&it)))
                })
            };
            cx.spawn(async move |this, cx| {
                let picture = picture.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(known) = this.importing.pictures.get_mut(&position)
                        && Arc::ptr_eq(&known.0, &content)
                    {
                        known.1 = picture;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Changes something about the current album.
    fn change_import(&mut self, change: impl FnOnce(&mut Album), cx: &mut Context<Self>) {
        let importing = &mut self.importing;
        if importing.is_busy() {
            return;
        }
        if let Some(import) = &mut importing.import
            && let Some(album) = import.albums.get_mut(importing.album)
        {
            change(album);
        }
        importing.update_plan();
        cx.notify();
    }

    fn go_to_import_step(&mut self, step: Step, cx: &mut Context<Self>) {
        let importing = &mut self.importing;
        if importing.is_busy() || importing.step == Step::Run {
            return;
        }
        importing.error = None;
        importing.step = step;
        importing.update_plan();
        cx.notify();
    }

    fn go_to_import_album(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(&album) = self.importing.wanted().get(row) {
            self.importing.album = album;
            self.importing.albums.show(row);
            self.importing.editions.show(0);
        }
        cx.notify();
    }

    /// After a change in the settings.
    pub fn update_import_settings(&mut self) {
        if let Some(import) = &mut self.importing.import {
            import.use_settings(&self.engine);
        }
        if !self.importing.is_busy() {
            self.importing.update_plan();
        }
    }

    fn save_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.importing.template.read(cx).value().trim().to_owned();
        if text != self.engine.config().name_template {
            self.change_setting(&Change::NameTemplate(text), window, cx);
        }
    }

    /// The box for the names, for the settings page.
    pub fn render_template(&self) -> impl IntoElement + use<> {
        gpui_kit::component::input::Input::new(&self.importing.template).id("name-template")
    }

    /// Where we are, for the toolbar.
    pub fn render_import_steps(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current = self.importing.step;
        let is_fixed = current == Step::Run || self.importing.is_busy();
        let steps = Step::ALL.into_iter().enumerate().map(|(index, step)| {
            Button::new(("import-step", index))
                .label(format!("{}. {}", index + 1, step.title()))
                .small()
                .map(|button| match step == current {
                    true => button.secondary(),
                    false => button.ghost().disabled(step > current || is_fixed),
                })
                .on_click(cx.listener(move |this, _, _, cx| this.go_to_import_step(step, cx)))
        });
        h_flex().gap_1().children(steps)
    }

    pub fn render_import(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let content = match self.importing.step {
            Step::Choose => self.render_choose(cx),
            Step::Match => self.render_match(cx),
            Step::Review => self.render_review(cx),
            Step::Plan => self.render_import_plan(cx),
            Step::Run => self.render_import_run(window, cx),
        };
        let error = self.importing.error.clone().map(|error| {
            div()
                .id("import-error")
                .test_support()
                .aria_label(error.clone())
                .flex_none()
                .px_7()
                .py_3()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(error)
        });
        v_flex()
            .id("import-page")
            .test_support()
            .size_full()
            .children(error)
            .child(content)
            .into_any_element()
    }

    /// The row with buttons below a page. `text` is on the left.
    fn render_import_buttons(
        &self,
        text: impl Into<SharedString>,
        buttons: impl IntoIterator<Item = Button>,
        cx: &Context<Self>,
    ) -> Div {
        let text = text.into();
        let is_busy = self.importing.is_busy();
        h_flex()
            .flex_none()
            .h(px(64.))
            .px_7()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .id("import-status")
                    .test_support()
                    .aria_label(text.clone())
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text),
            )
            .children(buttons.into_iter().map(|button| button.disabled(is_busy)))
    }

    fn back_button(&self, step: Step, cx: &mut Context<Self>) -> Button {
        Button::new("import-back")
            .label("Back")
            .outline()
            .on_click(cx.listener(move |this, _, _, cx| this.go_to_import_step(step, cx)))
    }

    /// The new albums, next to a page about one of them.
    fn render_import_albums(&self, cx: &mut Context<Self>) -> AnyElement {
        let wanted = self.importing.wanted();
        let current = wanted.iter().position(|&it| it == self.importing.album);
        self.importing.albums.render(
            wanted.len(),
            current,
            Self::go_to_import_album,
            Self::render_import_album,
            cx,
        )
    }

    fn render_import_album(
        &self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let element = div().id(("new-album", row));
        let Some(&position) = self.importing.wanted().get(row) else {
            return element;
        };
        let Some((import, plan)) = self
            .importing
            .import
            .as_ref()
            .zip(self.importing.plan.as_ref())
        else {
            return element;
        };
        let album = &import.albums[position];
        let status = if self.importing.step == Step::Match {
            match_status(album)
        } else {
            plan_status(album, &plan.albums[position].status)
        };
        let title = printable(&album.title());
        element
            .aria_label(format!("{title}, {}", status.0))
            .flex()
            .items_center()
            .h(px(60.))
            .px_3()
            .gap_3()
            .child(self.render_import_cover(position, px(40.), cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_medium().truncate().child(title))
                    .child(h_flex().child(if status.1 {
                        badge(status.0, cx)
                    } else {
                        let muted = cx.theme().muted_foreground;
                        let status = div().text_xs().text_color(muted).child(status.0);
                        status.into_any_element()
                    })),
            )
    }

    fn render_import_cover(
        &self,
        album: usize,
        size: gpui_kit::Pixels,
        cx: &Context<Self>,
    ) -> AnyElement {
        let picture = self.importing.pictures.get(&album);
        covers::draw(picture.map_or(&Cover::Missing, |(_, it)| it), size, cx)
    }
}

/// What to say about the release of an album, and whether someone should have a look.
fn match_status(album: &Album) -> (SharedString, bool) {
    let questions = album.questions();
    let is_open = questions
        .iter()
        .any(|it| matches!(it, Question::Release(_)));
    if is_open && album.release.is_none() {
        ("Nothing found".into(), true)
    } else if is_open {
        ("Please confirm".into(), true)
    } else if album.release.is_none() {
        ("Its own tags".into(), false)
    } else if album.is_confirmed {
        ("Chosen by you".into(), false)
    } else if album.matches.verdict.needs_attention() {
        ("Check this".into(), true)
    } else {
        ("Found".into(), false)
    }
}

/// What to say about an album, and whether someone should have a look.
fn plan_status(album: &Album, status: &Status) -> (SharedString, bool) {
    match status {
        Status::Skipped => ("Won't be imported".into(), false),
        Status::Impossible => ("Not possible".into(), true),
        Status::Undecided(questions) => {
            let count = recension_engine::core::text::count(questions.len(), "question");
            (count.into(), true)
        }
        Status::Ready if !album.is_confirmed && album.matches.verdict.needs_attention() => {
            ("Check the release".into(), true)
        }
        Status::Ready if album.unanswered.is_empty() => ("Ready".into(), false),
        Status::Ready => ("Ready, but something is missing".into(), false),
    }
}

impl Progress {
    /// Before the first of this many songs.
    pub fn new(total: usize) -> Self {
        Self {
            total,
            ..Self::default()
        }
    }

    /// Returns whether it's still going.
    pub fn follow<T>(&mut self, running: &Running<RunEvent, T>) -> bool {
        loop {
            match running.events().try_recv() {
                Ok(RunEvent::Preparing { album }) => {
                    self.album = album;
                    self.is_moving_in = false;
                }
                Ok(RunEvent::Prepared { done, total, .. }) => {
                    self.done = done;
                    self.total = total;
                }
                Ok(RunEvent::MovingIn { album }) => {
                    self.album = album;
                    self.is_moving_in = true;
                }
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
    }
}

#[cfg(test)]
impl Importing {
    /// Pretends that the first song came with these lyrics.
    pub fn ask_about_lyrics(&mut self, versions: [&str; 2]) {
        let versions = versions.map(str::to_owned).to_vec();
        self.import.as_mut().unwrap().albums[0].songs[0].lyrics = Lyrics::Ask(versions);
        self.update_plan();
    }
}
