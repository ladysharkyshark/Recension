//! The page that changes the tags, lyrics and covers of albums in the library.
//!
//! The engine's [`Edit`] has everything that someone decided. It stays open while they
//! look at other pages, until they write or cancel it.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, Subscription, Window, px, relative};
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::text::{count, printable};
use recension_engine::edit::{Album, Done, Edit, History, Planned, Undo, read_cover, read_lyrics};
use recension_engine::import::Event;
use recension_engine::import::run::{Event as RunEvent, Summary};
use recension_engine::{Running, covers as pictures};

use crate::covers::{self, Cover};
use crate::folder::{Chosen, FolderField};
use crate::import::{PICTURE, Progress};
use crate::list::List;
use crate::lossy::is_running;
use crate::main_window::{MainWindow, POLL};
use crate::sentence;
use crate::sidebar::Page;

mod view;

/// How many albums to fix at once. All their new covers are in memory.
pub const MOST_AT_ONCE: usize = 50;

/// What's going on in the background.
enum Work {
    Opening(Running<Event, Option<Edit>>, Option<Event>),
    /// Gets everything about another release for the album at this position.
    LookingUp(usize, Running<Event, Album>),
    Writing(Running<RunEvent, Done>, Progress),
    Undoing(Running<RunEvent, Done>),
}

/// What someone is typing.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// The values of this tag.
    Tag(String),
    /// A tag that isn't in the list.
    NewTag,
    /// The lyrics of the song at this position.
    Lyrics(usize),
}

/// The page, and what can be undone.
pub struct Editing {
    /// Where to go afterwards.
    back: Page,
    edit: Option<Edit>,
    /// What would happen right now.
    plan: Vec<Planned>,
    /// The albums that stay the way they are.
    skipped: HashSet<usize>,
    /// Where the albums are in the library.
    positions: Vec<Option<usize>>,
    work: Option<Work>,
    error: Option<SharedString>,
    /// The position of the album that the page is about.
    album: usize,
    albums: List,
    editions: List,
    /// Whether to show the releases, although nobody has to choose.
    shows_releases: bool,
    /// A search, or a link.
    text: Entity<InputState>,
    shows_new_tags: bool,
    /// Whether to show everything that can be changed by hand.
    is_by_hand: bool,
    /// The song that the tags are for. Without one, they're for all of them.
    song: Option<usize>,
    /// The path of the song that this has to start with.
    first_song: Option<PathBuf>,
    target: Option<Target>,
    /// The name of a new tag.
    name: Entity<InputState>,
    /// The values, one per line, or the lyrics.
    values: Entity<TextareaState>,
    cover_file: Entity<FolderField>,
    lyrics_file: Entity<FolderField>,
    /// The new cover of the current album, and what it's made from.
    picture: Option<(Arc<Vec<u8>>, Cover)>,
    history: History,
    _subscriptions: [Subscription; 3],
}

impl Editing {
    pub fn new(window: &mut Window, cx: &mut Context<MainWindow>) -> Self {
        let text = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search, or paste a MusicBrainz link")
        });
        let cover_file = cx.new(|cx| FolderField::for_file("cover-file", window, cx));
        let lyrics_file = cx.new(|cx| FolderField::for_file("lyrics-file", window, cx));
        let subscriptions = [
            cx.subscribe(&text, |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.look_up_edit(cx);
                }
            }),
            cx.subscribe(&cover_file, |this, _, event, cx| {
                let (Chosen::Typed(path) | Chosen::Picked(path)) = event;
                this.use_cover_file(path.clone(), cx);
            }),
            cx.subscribe_in(&lyrics_file, window, |this, _, event, window, cx| {
                let (Chosen::Typed(path) | Chosen::Picked(path)) = event;
                this.use_lyrics_file(path, window, cx);
            }),
        ];
        Self {
            back: Page::default(),
            edit: None,
            plan: Vec::new(),
            skipped: HashSet::new(),
            positions: Vec::new(),
            work: None,
            error: None,
            album: 0,
            albums: List::new("edit-albums", px(248.), cx),
            editions: List::new("edit-editions", relative(1.), cx),
            shows_releases: false,
            text,
            shows_new_tags: false,
            is_by_hand: false,
            song: None,
            first_song: None,
            target: None,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Name, such as MOOD")),
            values: cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 14)),
            cover_file,
            lyrics_file,
            picture: None,
            history: History::default(),
            _subscriptions: subscriptions,
        }
    }

    pub const fn is_busy(&self) -> bool {
        self.work.is_some()
    }

    /// Whether there's something to go back to.
    pub const fn is_open(&self) -> bool {
        self.edit.is_some() || matches!(self.work, Some(Work::Opening(..)))
    }

    /// The titles of the albums that the last change was about.
    pub fn last_change(&self) -> Option<impl Iterator<Item = &str>> {
        self.history.last().map(Undo::titles)
    }

    /// Drops everything that someone decided, but not what can be undone.
    fn close(&mut self) {
        self.edit = None;
        self.plan.clear();
        self.skipped.clear();
        self.positions.clear();
        self.error = None;
        self.album = 0;
        self.shows_releases = false;
        self.shows_new_tags = false;
        self.song = None;
        self.first_song = None;
        self.target = None;
        self.picture = None;
    }

    /// For another library, where nothing of this makes sense.
    pub fn reset(&mut self) {
        self.close();
        self.history = History::default();
    }

    fn current(&self) -> Option<&Album> {
        self.edit.as_ref()?.albums.get(self.album)
    }

    /// The songs that the tags are for.
    fn songs(&self) -> Vec<usize> {
        let count = self.current().map_or(0, |album| album.found.songs.len());
        self.song
            .map_or_else(|| (0..count).collect(), |it| vec![it])
    }

    /// Finds out again what would happen.
    fn update_plan(&mut self) {
        let Some(edit) = &self.edit else {
            return;
        };
        self.plan = edit.plan();
        for &album in &self.skipped {
            self.plan[album] = Planned::default();
        }
    }
}

impl MainWindow {
    /// Reads these albums, and looks for whatever `fixes` says.
    pub fn fix_albums(&mut self, albums: &[usize], fixes: &[ProblemKind], cx: &mut Context<Self>) {
        self.open_edit(albums, None, fixes, cx);
    }

    /// Lets someone change an album by hand, or a single song.
    pub fn edit_by_hand(&mut self, album: usize, song: Option<usize>, cx: &mut Context<Self>) {
        let song = song.map(|song| self.library.tracks()[song].track.path.clone());
        self.open_edit(&[album], song, &[], cx);
    }

    fn open_edit(
        &mut self,
        albums: &[usize],
        song: Option<PathBuf>,
        fixes: &[ProblemKind],
        cx: &mut Context<Self>,
    ) {
        if self.editing.is_open() {
            self.editing.error = Some("Write or cancel this first".into());
            self.show(Page::Edit, cx);
            return;
        }
        if self.is_busy() {
            self.show_error("Something else is still running. Try again later".into());
            cx.notify();
            return;
        }
        self.clear_message();
        self.editing.close();
        self.editing.back = self.page;
        self.editing.is_by_hand = fixes.is_empty();
        self.editing.first_song = song;
        let fixes: BTreeSet<_> = fixes.iter().copied().collect();
        let running = self.engine.open_edit(&self.library, albums, fixes);
        self.show(Page::Edit, cx);
        self.start_edit_work(Work::Opening(running, None), cx);
    }

    fn start_edit_work(&mut self, work: Work, cx: &mut Context<Self>) {
        self.editing.error = None;
        self.editing.work = Some(work);
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if !matches!(this.update(cx, Self::check_edit), Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Returns whether it's still going.
    fn check_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(work) = &mut self.editing.work else {
            return false;
        };
        cx.notify();
        let is_running = match work {
            Work::Opening(running, newest) => is_running(running, newest),
            Work::LookingUp(_, running) => is_running(running, &mut None),
            Work::Writing(running, progress) => progress.follow(running),
            Work::Undoing(running) => is_running(running, &mut None),
        };
        if is_running {
            return true;
        }
        let result = match self.editing.work.take() {
            Some(Work::Opening(running, _)) => {
                // It has read the albums again.
                self.load(cx);
                running.finish().map(|edit| match edit {
                    Some(edit) => self.start_editing(edit),
                    None => self.leave_edit(cx),
                })
            }
            Some(Work::LookingUp(position, running)) => running.finish().map(|album| {
                if let Some(edit) = &mut self.editing.edit {
                    edit.albums[position] = album;
                }
            }),
            Some(Work::Writing(running, _)) => {
                let result = running.finish().map(|done| self.finish_edit(done, cx));
                self.load(cx);
                result
            }
            Some(Work::Undoing(running)) => {
                match running.finish() {
                    Ok(done) => self.finish_undo(&done),
                    Err(error) => self.show_error(sentence(&error.to_string()).into()),
                }
                self.load(cx);
                Ok(())
            }
            None => Ok(()),
        };
        if let Err(error) = result {
            self.editing.error = Some(sentence(&error.to_string()).into());
        }
        self.update_edit(cx);
        false
    }

    fn start_editing(&mut self, edit: Edit) {
        let editing = &mut self.editing;
        let song = editing.first_song.take();
        editing.song = song.and_then(|song| edit.albums[0].song(&song));
        editing.edit = Some(edit);
        self.find_edited_albums();
    }

    /// Finds out where the albums are in the library, after it has been loaded.
    pub fn find_edited_albums(&mut self) {
        let library = &self.library;
        let albums = self.editing.edit.iter().flat_map(|edit| &edit.albums);
        let find = |album: &Album| {
            library.albums().iter().position(|known| {
                let first = &library.tracks()[known.tracks.start];
                album.song(&first.track.path).is_some()
            })
        };
        self.editing.positions = albums.map(find).collect();
    }

    /// After any change to what would happen.
    fn update_edit(&mut self, cx: &mut Context<Self>) {
        self.editing.update_plan();
        let songs = self.editing.songs().into_iter();
        // The box is below its tag, which may be gone now.
        if let Some(Target::Tag(name)) = &self.editing.target
            && let Some(album) = self.editing.current()
            && !songs
                .map(|song| album.tags(song))
                .any(|tags| tags.named(name).next().is_some())
        {
            self.editing.target = None;
        }
        self.load_edit_picture(cx);
        cx.notify();
    }

    /// Makes the new cover small, without blocking the window.
    fn load_edit_picture(&mut self, cx: &mut Context<Self>) {
        let cover = self
            .editing
            .current()
            .and_then(|album| album.cover.as_ref());
        let Some(content) = cover.map(|cover| Arc::clone(&cover.content)) else {
            self.editing.picture = None;
            return;
        };
        let known = self.editing.picture.as_ref();
        if known.is_some_and(|(known, _)| Arc::ptr_eq(known, &content)) {
            return;
        }
        self.editing.picture = Some((Arc::clone(&content), Cover::Loading));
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
                if let Some(known) = &mut this.editing.picture
                    && Arc::ptr_eq(&known.0, &content)
                {
                    known.1 = picture;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Changes something about the current album.
    fn change_edit(&mut self, change: impl FnOnce(&mut Album), cx: &mut Context<Self>) {
        let editing = &mut self.editing;
        if editing.is_busy() {
            return;
        }
        editing.error = None;
        if let Some(edit) = &mut editing.edit
            && let Some(album) = edit.albums.get_mut(editing.album)
        {
            change(album);
        }
        self.update_edit(cx);
    }

    fn go_to_edit_album(&mut self, row: usize, cx: &mut Context<Self>) {
        let editing = &mut self.editing;
        editing.album = row;
        editing.albums.show(row);
        editing.editions.show(0);
        editing.shows_releases = false;
        editing.song = None;
        editing.target = None;
        self.update_edit(cx);
    }

    /// Leaves the current album out, or not.
    fn skip_edit_album(&mut self, cx: &mut Context<Self>) {
        let editing = &mut self.editing;
        if !editing.skipped.remove(&editing.album) {
            editing.skipped.insert(editing.album);
        }
        self.update_edit(cx);
    }

    /// Uses one of the releases, or the album's own tags.
    fn pick_edit_release(&mut self, release: Option<usize>, cx: &mut Context<Self>) {
        let editing = &mut self.editing;
        if editing.is_busy() {
            return;
        }
        let Some(edit) = &mut editing.edit else {
            return;
        };
        edit.albums[editing.album].found.choose(release);
        // Without this, the page would be gone after choosing one.
        editing.shows_releases = true;
        let running = edit.details(editing.album);
        self.start_edit_work(Work::LookingUp(self.editing.album, running), cx);
    }

    fn look_up_edit(&mut self, cx: &mut Context<Self>) {
        let text = self.editing.text.read(cx).value().trim().to_owned();
        if text.is_empty() || self.editing.is_busy() {
            return;
        }
        if let Some(edit) = &self.editing.edit {
            let album = self.editing.album;
            let running = edit.look_up(album, text);
            self.editing.editions.show(0);
            self.start_edit_work(Work::LookingUp(album, running), cx);
        }
    }

    fn use_cover_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let album = self.editing.album;
        let cover = cx.background_spawn(async move { read_cover(&path) });
        cx.spawn(async move |this, cx| {
            let cover = cover.await;
            let _ = this.update(cx, |this, cx| {
                if this.editing.album != album {
                    return;
                }
                match cover {
                    Ok(cover) => this.change_edit(|album| album.cover = Some(cover), cx),
                    Err(error) => this.show_edit_error(&error, cx),
                }
            });
        })
        .detach();
    }

    /// Puts the lyrics from a file into the box.
    fn use_lyrics_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match read_lyrics(path) {
            Ok(text) => {
                self.editing.error = None;
                let values = self.editing.values.clone();
                values.update(cx, |values, cx| values.set_value(text, window, cx));
            }
            Err(error) => self.show_edit_error(&error, cx),
        }
        cx.notify();
    }

    fn show_edit_error(&mut self, error: &str, cx: &mut Context<Self>) {
        self.editing.error = Some(sentence(&printable(error)).into());
        cx.notify();
    }

    /// Opens the box for the values of a tag, or for lyrics.
    fn start_typing(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let Some(album) = self.editing.current() else {
            return;
        };
        let text = match &target {
            Target::NewTag => String::new(),
            Target::Tag(name) => {
                let songs = self.editing.songs().into_iter();
                let tags: Vec<_> = songs.map(|song| album.tags(song)).collect();
                view::shared_values(&tags, name)
                    .unwrap_or_default()
                    .join("\n")
            }
            Target::Lyrics(song) => {
                let new = album.lyrics.get(song).map(String::as_str);
                let text = new.or_else(|| album.found.songs[*song].lyrics.text());
                text.unwrap_or_default().to_owned()
            }
        };
        self.editing.error = None;
        self.editing.target = Some(target);
        let (name, values) = (self.editing.name.clone(), self.editing.values.clone());
        name.update(cx, |name, cx| name.set_value("", window, cx));
        values.update(cx, |values, cx| {
            values.set_value(text, window, cx);
            values.focus(window, cx);
        });
        cx.notify();
    }

    /// Uses what's in the box.
    fn finish_typing(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.editing.target.clone() else {
            return;
        };
        let text = self.editing.values.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.show_edit_error("enter something, or use the button that removes it", cx);
            return;
        }
        let name = match target {
            Target::Lyrics(song) => {
                self.editing.target = None;
                self.change_edit(|album| drop(album.lyrics.insert(song, text)), cx);
                return;
            }
            Target::Tag(name) => name,
            Target::NewTag => self.editing.name.read(cx).value().to_string(),
        };
        let values: Vec<_> = text.lines().map(|line| line.trim().to_owned()).collect();
        let songs = self.editing.songs();
        let mut result = Ok(());
        self.change_edit(|album| result = album.set_tag(songs, &name, &values), cx);
        match result {
            Ok(()) => self.editing.target = None,
            Err(error) => self.show_edit_error(&error.to_string(), cx),
        }
    }

    fn write_edit(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let editing = &self.editing;
        let Some(edit) = &editing.edit else {
            return;
        };
        let songs = editing.plan.iter().map(|it| it.retagged.len());
        let progress = Progress::new(songs.sum());
        let running = edit.run(&editing.plan);
        self.start_edit_work(Work::Writing(running, progress), cx);
    }

    fn finish_edit(&mut self, done: Done, cx: &mut Context<Self>) {
        let edit = self.editing.edit.take();
        let titles = edit.iter().flat_map(|edit| &edit.albums);
        let titles: Vec<_> = titles.map(|album| album.found.title()).collect();
        self.show_summary("Changed", "change", &titles, &done.summary);
        let is_complete = done.summary.failures.is_empty() && !done.summary.cancelled;
        self.editing.history.add(done.undo);
        self.leave_edit(cx);
        if is_complete && matches!(self.page, Page::ToFix(_)) {
            self.go_to_next_in_queue(cx);
        }
    }

    fn show_summary(&mut self, did: &str, act: &str, titles: &[String], summary: &Summary) {
        let failures = summary.failures.iter().map(|(album, error)| {
            printable(&format!("Couldn't {act} {}: {error}", titles[*album])).into()
        });
        let failures: Vec<SharedString> = failures.collect();
        let stopped = if summary.cancelled {
            ". Stopped early"
        } else {
            ""
        };
        if summary.imported.is_empty() {
            self.show_message(format!("Nothing changed{stopped}").into(), failures);
            return;
        }
        let albums = match summary.imported[..] {
            [album] => printable(&titles[album]),
            ref albums => count(albums.len(), "album"),
        };
        self.show_message(format!("{did} {albums}{stopped}").into(), failures);
    }

    /// Goes back without changing any files.
    fn leave_edit(&mut self, cx: &mut Context<Self>) {
        self.editing.close();
        self.show(self.editing.back, cx);
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        match &self.editing.work {
            Some(Work::Opening(running, _)) => running.cancel(),
            Some(Work::LookingUp(_, running)) => running.cancel(),
            Some(Work::Writing(running, _)) => running.cancel(),
            Some(Work::Undoing(_)) => {}
            None => self.leave_edit(cx),
        }
    }

    /// Takes back the last change.
    pub fn undo_edit(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() || self.editing.is_open() {
            return;
        }
        if let Some(undo) = self.editing.history.last() {
            let running = self.engine.undo(undo);
            self.start_edit_work(Work::Undoing(running), cx);
        }
    }

    fn finish_undo(&mut self, done: &Done) {
        let undo = self.editing.history.last();
        let titles = undo.iter().flat_map(|undo| undo.titles());
        let titles: Vec<_> = titles.map(str::to_owned).collect();
        self.show_summary(
            "Undid the changes to",
            "undo the changes to",
            &titles,
            &done.summary,
        );
        self.editing.history.undone(done);
    }
}
