//! The one window there is.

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
use gpui_kit::component::{ActiveTheme, Icon, Sizable, Size, StyledExt, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Decorations, Entity, SharedString, Subscription, TestSupportExt, Window,
    div, px,
};
use recension_engine::core::library::{AlbumOrder, Filter, Library};
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::text::count;
use recension_engine::covers::Covers;
use recension_engine::scan::{Event, Options};
use recension_engine::{Engine, Error, RunningScan};

use crate::covers::CoverStore;
use crate::info::{self, Selected, Tab};
use crate::rows::{Kind, Rows};
use crate::shelf::Shelf;
use crate::sidebar::{Page, thousands};
use crate::{Scan, Search};

/// How often to look at what a scan is doing.
const POLL: Duration = Duration::from_millis(100);

/// How many warnings to show after a scan.
const MOST_WARNINGS: usize = 5;

/// A sidebar, a page with a list, and details about one thing in it.
pub struct MainWindow {
    engine: Engine,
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
    table: Entity<TableState<Rows>>,
    pub covers: Entity<CoverStore>,
    pub selected: Option<Selected>,
    /// What to show about it.
    pub tab: Tab,
    is_loading: bool,
    scan: Option<CurrentScan>,
    message: Option<Message>,
    _subscriptions: [Subscription; 3],
}

struct CurrentScan {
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
    pub fn new(engine: Engine, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            cx.observe(&covers, |this, _, cx| {
                this.table.update(cx, |_, cx| cx.notify());
                cx.notify();
            }),
        ];
        let mut this = Self {
            engine,
            library: Arc::default(),
            counts: Default::default(),
            page: Page::default(),
            shows_table: false,
            order: AlbumOrder::default(),
            search,
            albums: Vec::new(),
            shelf: Shelf::new(cx),
            table,
            covers,
            selected: None,
            tab: Tab::default(),
            is_loading: false,
            scan: None,
            message: None,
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
        self.page = page;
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
                    Kind::Unreadable => Selected::Unreadable(position),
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

    const fn row_kind(&self) -> Kind {
        match self.page {
            Page::Tracks => Kind::Track,
            Page::ToFix(ProblemKind::Unreadable) => Kind::Unreadable,
            Page::Albums | Page::ToFix(_) => Kind::Album,
        }
    }

    const fn shows_shelf(&self) -> bool {
        matches!(self.page, Page::Albums) && !self.shows_table
    }

    /// Finds whatever matches the page and the search.
    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let mut found = self.library.find(Filter {
            text: &self.search.read(cx).value(),
            problem: match self.page {
                Page::ToFix(kind) => Some(kind),
                Page::Albums | Page::Tracks => None,
            },
        });
        self.library.sort_albums(&mut found.albums, self.order);
        self.albums.clone_from(&found.albums);
        let kind = self.row_kind();
        let positions = match kind {
            Kind::Album => found.albums,
            Kind::Track => found.tracks,
            Kind::Unreadable => found.unreadable,
        };
        let selected = match (self.selected, kind) {
            (Some(Selected::Album(position)), Kind::Album)
            | (Some(Selected::Track(position)), Kind::Track)
            | (Some(Selected::Unreadable(position)), Kind::Unreadable) => Some(position),
            _ => None,
        };
        let selected = positions.iter().position(|&at| Some(at) == selected);
        self.shelf.show(selected.unwrap_or(0));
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
        cx.notify();
    }

    pub fn sort(&mut self, order: AlbumOrder, cx: &mut Context<Self>) {
        self.order = order;
        self.update_rows(cx);
    }

    /// Gets the library from the index, without blocking the window.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.is_loading = true;
        let engine = self.engine.clone();
        let library = cx.background_spawn(async move { Ok((engine.library()?, engine.covers()?)) });
        cx.spawn(async move |this, cx| {
            let library = library.await;
            // If the window is gone, nobody needs it.
            let _ = this.update(cx, |this, cx| this.on_loaded(library, cx));
        })
        .detach();
        cx.notify();
    }

    fn on_loaded(&mut self, loaded: Result<(Library, Covers), Error>, cx: &mut Context<Self>) {
        self.is_loading = false;
        match loaded {
            Ok((library, covers)) => {
                self.selected = self
                    .selected
                    .and_then(|selected| find_again(selected, &self.library, &library));
                self.counts = ProblemKind::ALL.map(|kind| library.count(kind));
                self.library = Arc::new(library);
                self.covers.update(cx, |store, cx| {
                    store.set_library(Arc::clone(&self.library), Arc::new(covers), cx);
                });
                self.update_rows(cx);
            }
            Err(error) => self.message = Some(Message::error(&error)),
        }
        cx.notify();
    }

    fn start_scan(&mut self, cx: &mut Context<Self>) {
        if self.scan.is_some() {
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
                Err(error) => Message::error(&error),
            });
            // Even a scan that fails halfway may have saved something.
            self.load(cx);
        }
        false
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .h(px(52.))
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
            .child(div().flex_1())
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
        let rows = self.table.read(cx).delegate();
        let thing = match rows.kind {
            Kind::Album => "album",
            Kind::Track => "track",
            Kind::Unreadable => "unreadable file",
        };
        let number = rows.positions.len();
        let plural = if number == 1 { "" } else { "s" };
        let shown: SharedString = format!("{} {thing}{plural}", thousands(number)).into();
        h_flex()
            .w_full()
            .justify_between()
            .gap_4()
            .child(left)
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
        h_flex()
            .w_full()
            .gap_4()
            .child(div().w(px(220.)).flex_none().child(text))
            .child(
                div().flex_1().child(
                    Progress::new("progress")
                        .loading(value.is_none())
                        .value(value.unwrap_or(0.)),
                ),
            )
            .child(
                Button::new("cancel")
                    .label("Cancel")
                    .xsmall()
                    .outline()
                    .on_click(cx.listener(|this, _, _, _| {
                        if let Some(scan) = &this.scan {
                            scan.running.cancel();
                        }
                    })),
            )
    }

    fn render_content(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let is_empty = self.library.tracks().is_empty() && self.library.unreadable().is_empty();
        if is_empty {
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
        let list = if self.shows_shelf() {
            self.render_shelf(cx)
        } else {
            let height = match self.row_kind() {
                Kind::Album => px(44.),
                Kind::Track | Kind::Unreadable => px(32.),
            };
            DataTable::new(&self.table)
                .bordered(false)
                .with_size(Size::Size(height))
                .header_row_height(px(32.))
                .accessibility_label(self.page.title())
                .into_any_element()
        };
        h_flex()
            .size_full()
            .items_start()
            .child(div().flex_1().min_w_0().h_full().child(list))
            .child(
                div()
                    .w(info::WIDTH)
                    .h_full()
                    .flex_none()
                    .child(self.render_info(window, cx)),
            )
            .into_any_element()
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
                    .child(self.render_sidebar(cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.render_toolbar(cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .child(self.render_content(window, cx)),
                            ),
                    ),
            )
            .child(StatusBar::new().px_3().child(self.render_status(cx)))
    }
}

impl Message {
    fn error(error: &Error) -> Self {
        Self {
            text: error.to_string().into(),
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
        self.scan.is_none() && !self.is_loading
    }
}
