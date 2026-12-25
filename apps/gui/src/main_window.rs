//! The one window there is.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants, Toggle, ToggleGroup, ToggleVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable, Size, StyledExt, TitleBar, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Decorations, Div, Entity, Pixels, SharedString, Subscription,
    TestSupportExt, Window, div, px,
};
use recension_engine::config::{Change, FirstPage, Folders};
use recension_engine::core::library::{AlbumOrder, Filter, Library};
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::text::{count, printable};
use recension_engine::covers::Covers;
use recension_engine::matching::{self, Pick};
use recension_engine::scan::{Event, Options};
use recension_engine::{Engine, Error, RunningScan};

use crate::artists::Artists;
use crate::convert::Convert;
use crate::covers::{CoverStore, Loaded};
use crate::edit::{Editing, MOST_AT_ONCE};
use crate::folder::{Chosen, FolderField};
use crate::import::Importing;
use crate::info::{self, Selected, Tab};
use crate::list::List;
use crate::lossy::Lossy;
use crate::part::Part;
use crate::problems::can_fix;
use crate::release::{Finding, Releases};
use crate::rows::{Kind, Rows};
use crate::settings::apply_theme;
use crate::shelf::Shelf;
use crate::sidebar::{self, Page, thousands};
use crate::{Scan, Search};

/// How often to look at what a scan is doing.
pub const POLL: Duration = Duration::from_millis(100);

/// How many warnings to show after a scan.
const MOST_WARNINGS: usize = 5;

const TOOLBAR: Pixels = px(52.);

/// A sidebar, a page with a list, and details about one thing in it.
pub struct MainWindow {
    pub engine: Engine,
    pub folders: Folders,
    /// Where the music is, for the settings page.
    pub folder: Entity<FolderField>,
    /// Where the lossy copy is.
    pub lossy_folder: Entity<FolderField>,
    pub library: Arc<Library>,
    /// How often each problem occurs, in the order of [`ProblemKind::ALL`].
    pub counts: [usize; ProblemKind::ALL.len()],
    pub page: Page,
    /// Whether to show albums as a table instead of covers.
    shows_table: bool,
    order: AlbumOrder,
    search: Entity<InputState>,
    /// What the shelf shows, as positions in the library.
    pub albums: Vec<usize>,
    pub shelf: Shelf,
    pub artists: Artists,
    /// What has the problem that the page is about.
    pub queue: Vec<Selected>,
    pub queue_list: List,
    table: Entity<TableState<Rows>>,
    pub covers: Entity<CoverStore>,
    pub selected: Option<Selected>,
    /// What to show about it.
    pub tab: Tab,
    is_loading: bool,
    is_first_load: bool,
    pub scan: Option<CurrentScan>,
    #[cfg(feature = "driver")]
    pub clicked: Option<gpui_kit::Point<Pixels>>,
    pub lossy: Lossy,
    pub convert: Convert,
    pub importing: Importing,
    pub editing: Editing,
    pub releases: Releases,
    message: Option<Message>,
    sidebar: Entity<Part>,
    toolbar: Entity<Part>,
    /// Everything below the toolbar, apart from the details.
    pub content: Entity<Part>,
    details: Entity<Part>,
    _subscriptions: [Subscription; 6],
}

pub struct CurrentScan {
    running: RunningScan,
    newest: Option<Event>,
}

/// How the last thing went.
struct Message {
    text: SharedString,
    warnings: Vec<SharedString>,
    is_error: bool,
}

impl MainWindow {
    pub fn new(
        engine: Engine,
        folders: Folders,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        apply_theme(engine.config().theme, window, cx);
        let library = engine.config().library.to_string_lossy().into_owned();
        let folder = cx.new(|cx| FolderField::new("folder", library, window, cx));
        let copy = engine.config().lossy_copy.as_deref();
        let copy = copy.map_or(String::new(), |copy| copy.to_string_lossy().into_owned());
        let lossy_folder = cx.new(|cx| FolderField::new("lossy-folder", copy, window, cx));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        search.update(cx, |search, cx| search.focus(window, cx));
        let covers = cx.new(|_| CoverStore::default());
        let rows = Rows {
            covers: Some(covers.clone()),
            ..Rows::default()
        };
        let table = cx.new(|cx| TableState::new(rows, window, cx).col_selectable(false));
        let subscriptions = [
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.update_rows(cx);
                }
            }),
            cx.subscribe(&table, Self::on_table_event),
            cx.subscribe_in(&folder, window, |this, _, event, window, cx| {
                let (Chosen::Typed(path) | Chosen::Picked(path)) = event;
                this.change_setting(&Change::Library(path.clone()), window, cx);
            }),
            cx.subscribe_in(&lossy_folder, window, |this, _, event, window, cx| {
                let (Chosen::Typed(path) | Chosen::Picked(path)) = event;
                this.change_setting(&Change::LossyCopy(path.clone()), window, cx);
            }),
            cx.observe_window_appearance(window, |this, window, cx| {
                apply_theme(this.engine.config().theme, window, cx);
            }),
            cx.subscribe(&covers, |this, _, Loaded(album), cx| {
                this.table.update(cx, |_, cx| cx.notify());
                this.content.update(cx, |_, cx| cx.notify());
                if this.selected_album() == Some(*album) {
                    this.details.update(cx, |_, cx| cx.notify());
                }
            }),
        ];
        let releases = Releases::new(&engine.config().countries, window, cx);
        let importing = Importing::new(&engine.config().name_template, window, cx);
        let editing = Editing::new(window, cx);
        let mut this = Self {
            engine,
            folders,
            folder,
            lossy_folder,
            library: Arc::default(),
            counts: Default::default(),
            page: Page::default(),
            shows_table: false,
            order: AlbumOrder::default(),
            search,
            albums: Vec::new(),
            shelf: Shelf::new(cx),
            artists: Artists::new(cx),
            queue: Vec::new(),
            queue_list: List::new("to-fix", px(276.), cx),
            table,
            covers,
            selected: None,
            tab: Tab::default(),
            is_loading: false,
            is_first_load: true,
            scan: None,
            #[cfg(feature = "driver")]
            clicked: None,
            lossy: Lossy::default(),
            convert: Convert::default(),
            importing,
            editing,
            releases,
            message: None,
            sidebar: Part::new(|this, _, cx| this.render_sidebar(cx).into_any_element(), cx),
            toolbar: Part::new(|this, _, cx| this.render_toolbar(cx).into_any_element(), cx),
            content: Part::new(|this, window, cx| this.render_content(window, cx), cx),
            details: Part::new(|this, window, cx| this.render_info(window, cx), cx),
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    /// Shows the details of something.
    pub fn select(&mut self, selected: Selected, cx: &mut Context<Self>) {
        self.selected = Some(selected);
        cx.notify();
    }

    /// The selected album, or the one that the selected track is on.
    pub fn selected_album(&self) -> Option<usize> {
        match self.selected? {
            Selected::Album(position) => Some(position),
            Selected::Track(position) => Some(self.library.tracks()[position].album),
            Selected::Unreadable(_) => None,
        }
    }

    /// Goes to another page.
    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if page != Page::Release {
            self.releases.leave();
        }
        self.page = page;
        let to_remember = match page {
            Page::Artists => Some(FirstPage::Artists),
            Page::Albums => Some(FirstPage::Albums),
            Page::Tracks => Some(FirstPage::Tracks),
            Page::ToFix(_) => Some(FirstPage::ToFix),
            Page::Release | Page::Edit | Page::Import | Page::LossyCopy | Page::Settings => None,
        };
        if let Some(page) = to_remember {
            // If this fails, it only starts with another page next time.
            drop(self.engine.remember_page(page));
        }
        if let (Page::Artists, Some(album)) = (page, self.selected_album()) {
            self.artists.go_to_artist_of(album);
        }
        self.update_rows(cx);
    }

    fn on_table_event(
        &mut self,
        table: Entity<TableState<Rows>>,
        event: &TableEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TableEvent::SelectRow(row) => {
                let rows = table.read(cx).delegate();
                let Some(&position) = rows.positions.get(*row) else {
                    return;
                };
                let selected = match rows.kind {
                    Kind::Album => Selected::Album(position),
                    Kind::Track => Selected::Track(position),
                };
                self.select(selected, cx);
            }
            TableEvent::ColumnWidthsChanged(widths) => table.update(cx, |table, _| {
                let rows = table.delegate_mut();
                rows.widths.insert(rows.kind, widths.clone());
            }),
            _ => {}
        }
    }

    /// Finds whatever matches the page and the search.
    pub fn update_rows(&mut self, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value();
        let mut found = self.library.find(Filter {
            text: &text,
            problem: match self.page {
                Page::ToFix(kind) => Some(kind),
                _ => None,
            },
        });
        self.library.sort_albums(&mut found.albums, self.order);
        match self.page {
            Page::Artists => {
                self.albums = self.artists.search(&text, &self.library);
                let selected = self.selected_album();
                if !selected.is_some_and(|album| self.albums.contains(&album)) {
                    self.selected = self.albums.first().copied().map(Selected::Album);
                }
                self.show_selected_on_shelf();
            }
            Page::Albums => {
                self.albums.clone_from(&found.albums);
                self.show_selected_on_shelf();
                self.fill_table(Kind::Album, found.albums, cx);
            }
            Page::Tracks => self.fill_table(Kind::Track, found.tracks, cx),
            Page::Release | Page::Edit | Page::Import | Page::LossyCopy | Page::Settings => {}
            Page::ToFix(ProblemKind::Unreadable) => {
                let files = found.unreadable.into_iter();
                self.queue = files.map(Selected::Unreadable).collect();
                self.start_queue();
            }
            Page::ToFix(_) => {
                self.queue = found.albums.into_iter().map(Selected::Album).collect();
                self.start_queue();
            }
        }
        cx.notify();
    }

    fn show_selected_on_shelf(&self) {
        let selected = self.selected_album();
        let mut albums = self.albums.iter();
        let index = albums.position(|&album| Some(album) == selected);
        self.shelf.show(index.unwrap_or(0));
    }

    fn fill_table(&self, kind: Kind, positions: Vec<usize>, cx: &mut Context<Self>) {
        let selected = match (self.selected, kind) {
            (Some(Selected::Album(position)), Kind::Album)
            | (Some(Selected::Track(position)), Kind::Track) => Some(position),
            _ => None,
        };
        let selected = positions.iter().position(|&at| Some(at) == selected);
        let library = Arc::clone(&self.library);
        self.table.update(cx, |table, cx| {
            let rows = table.delegate_mut();
            let is_same_list = rows.kind == kind && Arc::ptr_eq(&rows.library, &library);
            rows.library = library;
            rows.kind = kind;
            rows.positions = positions;
            if !is_same_list {
                // Positions mean something else now.
                table.clear_selection(cx);
            }
            table.refresh(cx);
            if let Some(row) = selected {
                table.set_selected_row(row, cx);
            }
            if !table.delegate().positions.is_empty() {
                table.scroll_to_row(selected.unwrap_or(0), cx);
            }
            cx.notify();
        });
    }

    fn first_page(&self) -> Page {
        match self.engine.first_page() {
            // It's never the last one, because that's another one's name.
            FirstPage::Albums | FirstPage::Last => Page::Albums,
            FirstPage::Artists => Page::Artists,
            FirstPage::Tracks => Page::Tracks,
            FirstPage::ToFix => {
                let kinds = ProblemKind::ALL.into_iter().zip(self.counts);
                let most = kinds.rev().max_by_key(|&(_, count)| count);
                most.map_or(Page::Albums, |(kind, _)| Page::ToFix(kind))
            }
        }
    }

    pub fn sort(&mut self, order: AlbumOrder, cx: &mut Context<Self>) {
        self.order = order;
        self.update_rows(cx);
    }

    /// Gets the library from the index, without blocking the window.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.is_loading = true;
        let engine = self.engine.clone();
        let library = cx.background_spawn(async move {
            let library = engine.library()?;
            let covers = engine.covers(&library)?;
            let picks = engine.picks(&library)?;
            Ok((library, covers, picks, engine.has_unfinished_import()?))
        });
        cx.spawn(async move |this, cx| {
            let library = library.await;
            // If the window is gone, nobody needs it.
            let _ = this.update(cx, |this, cx| this.on_loaded(library, cx));
        })
        .detach();
        cx.notify();
    }

    fn on_loaded(&mut self, loaded: Result<FromIndex, Error>, cx: &mut Context<Self>) {
        self.is_loading = false;
        match loaded {
            Ok((library, covers, picks, is_unfinished)) => {
                self.importing.is_unfinished = is_unfinished;
                self.selected = self
                    .selected
                    .and_then(|selected| find_again(selected, &self.library, &library));
                let album = self.releases.album.and_then(|album| {
                    match find_again(Selected::Album(album), &self.library, &library)? {
                        Selected::Album(album) => Some(album),
                        _ => None,
                    }
                });
                self.releases.album = album;
                self.releases.picks = picks;
                if self.page == Page::Release && album.is_none() {
                    self.releases.leave();
                    self.page = Page::Albums;
                }
                self.counts = ProblemKind::ALL.map(|kind| library.count(kind));
                self.library = Arc::new(library);
                self.artists.load(&self.library);
                self.find_edited_albums();
                // Leaves whoever was quicker where they are.
                if self.is_first_load && self.page == Page::default() {
                    self.page = self.first_page();
                }
                self.is_first_load = false;
                self.covers.update(cx, |store, cx| {
                    store.set_library(Arc::clone(&self.library), Arc::new(covers), cx);
                });
                self.update_rows(cx);
            }
            Err(error) => self.message = Some(Message::error(error.to_string())),
        }
        cx.notify();
    }

    pub fn start_scan(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        self.message = None;
        self.scan = Some(CurrentScan {
            running: self.engine.scan(Options::default()),
            newest: None,
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if !matches!(this.update(cx, Self::check_scan), Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub fn show_message(&mut self, text: SharedString, warnings: Vec<SharedString>) {
        self.message = Some(Message {
            text,
            warnings,
            is_error: false,
        });
    }

    pub fn clear_message(&mut self) {
        self.message = None;
    }

    pub fn show_error(&mut self, text: SharedString) {
        self.message = Some(Message::error(text));
    }

    /// Returns whether the scan is still going.
    fn check_scan(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(scan) = &mut self.scan else {
            return false;
        };
        cx.notify();
        loop {
            match scan.running.events().try_recv() {
                Ok(event) => scan.newest = Some(event),
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        if let Some(scan) = self.scan.take() {
            self.message = Some(match scan.running.finish() {
                Ok(summary) => Message {
                    text: if summary.cancelled {
                        "Stopped early, but kept what it had read so far".into()
                    } else {
                        summary.to_string().into()
                    },
                    warnings: summary.warnings().into_iter().map(Into::into).collect(),
                    is_error: false,
                },
                Err(error) => Message::error(error.to_string()),
            });
            // Even a scan that fails halfway may have saved something.
            self.load(cx);
        }
        false
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bar = h_flex()
            .w_full()
            .h(TOOLBAR)
            .flex_none()
            .pl_5()
            .pr_3()
            .gap_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .whitespace_nowrap()
                    .child(self.page.title()),
            )
            .when(self.page == Page::Albums, |bar| {
                bar.child(self.render_view_switch(cx))
                    .child(self.render_order(cx))
            })
            .when(self.page == Page::Artists, |bar| {
                bar.child(self.render_artist_switch(cx))
            })
            .child(div().flex_1());
        if self.page == Page::Settings {
            let file = printable(&self.folders.config_file().to_string_lossy());
            return bar.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Saved in {file}")),
            );
        }
        if self.page == Page::LossyCopy {
            let folder = self.engine.config().lossy_copy.as_deref();
            return bar.children(folder.map(|folder| {
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(printable(&folder.to_string_lossy()))
            }));
        }
        if self.page == Page::Import {
            return bar.child(self.render_import_steps(cx));
        }
        if self.page == Page::Release {
            return bar.child(self.render_look_up(cx));
        }
        if self.page == Page::Edit {
            return bar;
        }
        bar.when(self.page == Page::ToFix(ProblemKind::MusicBrainz), |bar| {
            bar.child(self.render_find(cx))
        })
        .children(self.render_fix_all(cx))
        .child(
            div().w(px(250.)).flex_shrink(1.).child(
                Input::new(&self.search)
                    .id("search")
                    .prefix(Icon::new(IconName::Search).text_color(cx.theme().muted_foreground))
                    .cleanable(true),
            ),
        )
        .child(
            Button::new("scan")
                .icon(IconName::RefreshCw)
                .label("Scan")
                .outline()
                .tooltip("Look for new and changed files")
                .loading(self.scan.is_some())
                .disabled(self.scan.is_none() && self.is_busy())
                .on_click(cx.listener(|this, _, _, cx| this.start_scan(cx))),
        )
    }

    /// Switches between covers and the table.
    fn render_view_switch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        ToggleGroup::new("view")
            .segmented()
            .outline()
            .single()
            .accessibility_label("View")
            .child(
                Toggle::new("shelf-view")
                    .icon(IconName::LayoutGrid)
                    .tooltip("Covers")
                    .checked(!self.shows_table),
            )
            .child(
                Toggle::new("table-view")
                    .icon(IconName::List)
                    .tooltip("Table")
                    .checked(self.shows_table),
            )
            .on_click(cx.listener(|this, checked: &Vec<bool>, _, cx| {
                // Clicking the current one unchecks it. Just stay there.
                if let Some(index) = checked.iter().position(|&checked| checked) {
                    this.shows_table = index == 1;
                    this.update_rows(cx);
                }
            }))
    }

    fn render_order(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        const fn title(order: AlbumOrder) -> &'static str {
            match order {
                AlbumOrder::Artist => "By artist",
                AlbumOrder::Title => "By title",
                AlbumOrder::Year => "Newest first",
            }
        }
        let view = cx.entity();
        let current = self.order;
        Button::new("order")
            .label(title(current))
            .ghost()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, window, _| {
                [AlbumOrder::Artist, AlbumOrder::Title, AlbumOrder::Year]
                    .into_iter()
                    .fold(menu, |menu, order| {
                        menu.item(
                            PopupMenuItem::new(title(order))
                                .checked(order == current)
                                .on_click(window.listener_for(&view, move |this, _, _, cx| {
                                    this.sort(order, cx);
                                })),
                        )
                    })
            })
    }

    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        if let Some(scan) = &self.scan {
            return self.render_progress(scan, cx).into_any_element();
        }
        if let Some(finding) = &self.releases.finding {
            return render_finding(finding, cx).into_any_element();
        }
        let (text, warnings, is_error) = match &self.message {
            Some(message) => (
                message.text.clone(),
                &message.warnings[..],
                message.is_error,
            ),
            None if self.is_loading => ("Loading…".into(), &[][..], false),
            None => (SharedString::default(), &[][..], false),
        };
        let hidden = warnings.len().saturating_sub(MOST_WARNINGS);
        let left = div()
            .id("message")
            .test_support()
            .aria_label(text.clone())
            .when(is_error, |left| left.text_color(cx.theme().danger))
            .child(text)
            .children(warnings.iter().take(MOST_WARNINGS).cloned())
            .when(hidden > 0, |left| {
                left.child(format!("and {}", count(hidden, "more warning")))
            });
        let (number, thing) = match self.page {
            Page::Artists => (self.artists.shown(), "artist"),
            Page::Albums => (self.albums.len(), "album"),
            Page::Tracks => (self.table.read(cx).delegate().positions.len(), "track"),
            Page::ToFix(ProblemKind::Unreadable) => (self.queue.len(), "unreadable file"),
            Page::ToFix(_) => (self.queue.len(), "album"),
            Page::Release | Page::Edit | Page::Import | Page::LossyCopy | Page::Settings => {
                (self.library.tracks().len(), "track")
            }
        };
        let plural = if number == 1 { "" } else { "s" };
        let shown: SharedString = format!("{} {thing}{plural}", thousands(number)).into();
        h_flex()
            .w_full()
            .justify_between()
            .gap_4()
            .child(left)
            .child(div().flex_1())
            .children(self.render_undo(cx))
            .child(
                div()
                    .id("shown")
                    .test_support()
                    .aria_label(shown.clone())
                    .flex_none()
                    .child(shown),
            )
            .into_any_element()
    }

    /// The button that takes back the last change, for the status bar.
    fn render_undo(&self, cx: &mut Context<Self>) -> Option<Button> {
        let titles: Vec<_> = self.editing.last_change()?.collect();
        let what = match titles[..] {
            [title] => printable(title),
            ref titles => count(titles.len(), "album"),
        };
        Some(
            Button::new("undo")
                .label("Undo")
                .xsmall()
                .outline()
                .tooltip(format!("Take back the changes to {what}"))
                .disabled(self.is_busy() || self.editing.is_open())
                .on_click(cx.listener(|this, _, _, cx| this.undo_edit(cx))),
        )
    }

    /// The button that fixes the first albums of the queue, for the toolbar.
    fn render_fix_all(&self, cx: &mut Context<Self>) -> Option<Button> {
        let Page::ToFix(kind) = self.page else {
            return None;
        };
        // One album has its own button.
        if self.queue.len() < 2 || !can_fix(kind) {
            return None;
        }
        let label = if self.queue.len() > MOST_AT_ONCE {
            format!("Fix the first {MOST_AT_ONCE}")
        } else {
            "Fix all".to_owned()
        };
        Some(
            Button::new("fix-all")
                .label(label)
                .outline()
                .tooltip("Look for what's missing. Nothing changes before you say so")
                .disabled(self.is_busy())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let albums = this.queue.iter().take(MOST_AT_ONCE);
                    let albums = albums.filter_map(|item| match item {
                        Selected::Album(album) => Some(*album),
                        _ => None,
                    });
                    this.fix_albums(&albums.collect::<Vec<_>>(), &[kind], cx);
                })),
        )
    }

    fn render_progress(
        &self,
        scan: &CurrentScan,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (text, value) = match &scan.newest {
            None => ("Starting".to_owned(), None),
            Some(Event::Listing { files }) => (format!("Found {}", count(*files, "file")), None),
            Some(Event::Reading { done, total, .. }) => (
                format!("Read {done} of {}", count(*total, "file")),
                Some(*done as f32 / *total as f32 * 100.),
            ),
        };
        progress(text, value).child(cancel_button().on_click(cx.listener(|this, _, _, _| {
            if let Some(scan) = &this.scan {
                scan.running.cancel();
            }
        })))
    }

    fn render_content(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !matches!(
            self.page,
            Page::Edit | Page::Import | Page::LossyCopy | Page::Settings
        ) && self.is_empty()
        {
            let is_busy = self.is_loading || self.scan.is_some();
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .when(!is_busy, |page| {
                    page.child("There's no music in the index yet").child(
                        Button::new("first-scan")
                            .label("Scan the library")
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| this.start_scan(cx))),
                    )
                })
                .into_any_element();
        }
        let table = |height| {
            DataTable::new(&self.table)
                .bordered(false)
                .with_size(Size::Size(height))
                .header_row_height(px(32.))
                .accessibility_label(self.page.title())
                .into_any_element()
        };
        if self.has_details() {
            // Keeps its cover from being forgotten, because the details may not
            // be drawn again for a long time.
            self.info_cover(window, cx);
        }
        match self.page {
            Page::Edit => self.render_edit(window, cx),
            Page::Import => self.render_import(window, cx),
            Page::LossyCopy => self.render_lossy(cx),
            Page::Settings => self.render_settings(cx),
            Page::Release => self.render_release(cx),
            Page::ToFix(kind) => self.render_to_fix(kind, window, cx),
            Page::Artists => self.render_artists(cx),
            Page::Albums if !self.shows_table => self.render_shelf(cx),
            Page::Albums => table(px(44.)),
            Page::Tracks => table(px(32.)),
        }
    }

    /// Whether the page has details about the selected thing next to it.
    fn has_details(&self) -> bool {
        match self.page {
            Page::Release
            | Page::Edit
            | Page::Import
            | Page::LossyCopy
            | Page::Settings
            | Page::ToFix(_) => false,
            Page::Artists | Page::Albums | Page::Tracks => !self.is_empty(),
        }
    }

    fn is_empty(&self) -> bool {
        self.library.tracks().is_empty() && self.library.unreadable().is_empty()
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Some Wayland desktops, like GNOME, leave the title bar to the app.
        let needs_title_bar = matches!(window.window_decorations(), Decorations::Client { .. });
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_drop(cx.listener(Self::on_drop))
            .on_action(cx.listener(|this, _: &Scan, _, cx| this.start_scan(cx)))
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                this.search
                    .update(cx, |search, cx| search.focus(window, cx));
            }))
            .when(needs_title_bar, |view| {
                view.child(TitleBar::new().child("Recension"))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(Part::show(
                        &self.sidebar,
                        |it| it.w(sidebar::WIDTH).h_full(),
                        window,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(Part::show(
                                &self.toolbar,
                                |it| it.w_full().h(TOOLBAR),
                                window,
                            ))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .items_start()
                                    .child(Part::show(
                                        &self.content,
                                        |it| it.flex_1().min_w_0().h_full(),
                                        window,
                                    ))
                                    .when(self.has_details(), |row| {
                                        row.child(Part::show(
                                            &self.details,
                                            |it| it.flex_none().w(info::WIDTH).h_full(),
                                            window,
                                        ))
                                    }),
                            ),
                    ),
            )
            .child(StatusBar::new().px_3().child(self.render_status(cx)))
            .map(|view| {
                #[cfg(feature = "driver")]
                let view = self.show_clicks(view, cx);
                view
            })
    }
}

/// What comes from the index at once.
type FromIndex = (Library, Covers, HashMap<usize, Pick>, bool);

fn render_finding(finding: &Finding, cx: &Context<MainWindow>) -> impl IntoElement + use<> {
    let (text, value) = match &finding.newest {
        Some(matching::Event::Searching { done, total, title }) => (
            format!(
                "Album {} of {total}: {}",
                done + 1,
                printable(title.as_deref().unwrap_or("No title"))
            ),
            Some(*done as f32 / *total as f32 * 100.),
        ),
        _ => ("Starting".to_owned(), None),
    };
    progress(text, value).child(cancel_button().on_click(cx.listener(|this, _, _, _| {
        if let Some(finding) = &this.releases.finding {
            finding.running.cancel();
        }
    })))
}

/// What's happening, and a bar from 0 to 100 if it's known how far it is.
fn progress(text: String, value: Option<f32>) -> Div {
    h_flex()
        .w_full()
        .gap_4()
        .child(div().w(px(220.)).flex_none().truncate().child(text))
        .child(
            div().flex_1().child(
                Progress::new("progress")
                    .loading(value.is_none())
                    .value(value.unwrap_or(0.)),
            ),
        )
}

fn cancel_button() -> Button {
    Button::new("cancel").label("Cancel").xsmall().outline()
}

impl Message {
    fn error(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            warnings: Vec::new(),
            is_error: true,
        }
    }
}

/// Finds something from the `old` library in the `new` one, where it's probably
/// in another position.
fn find_again(selected: Selected, old: &Library, new: &Library) -> Option<Selected> {
    let track = |position: usize| {
        let path = &old.tracks()[position].track.path;
        new.tracks().iter().position(|t| t.track.path == *path)
    };
    match selected {
        Selected::Track(position) => track(position).map(Selected::Track),
        Selected::Album(position) => old.albums()[position]
            .tracks
            .clone()
            .find_map(track)
            .map(|position| Selected::Album(new.tracks()[position].album)),
        Selected::Unreadable(position) => {
            let path = &old.unreadable()[position].path;
            let position = new.unreadable().iter().position(|file| file.path == *path);
            position.map(Selected::Unreadable)
        }
    }
}

#[cfg(test)]
impl MainWindow {
    pub const fn table(&self) -> &Entity<TableState<Rows>> {
        &self.table
    }

    pub const fn selected(&self) -> Option<Selected> {
        self.selected
    }

    pub const fn is_idle(&self) -> bool {
        !self.is_busy() && !self.is_loading && !self.releases.is_searching()
    }
}
