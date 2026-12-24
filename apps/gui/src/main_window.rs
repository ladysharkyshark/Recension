//! The one window there is.

use std::sync::Arc;
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants, Toggle, ToggleGroup, ToggleVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, Sizable, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Decorations, Entity, SharedString, Subscription, TestSupportExt, Window,
    div, px,
};
use recension_engine::core::library::{Filter, Library};
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::text::count;
use recension_engine::scan::{Event, Options};
use recension_engine::{Engine, Error, RunningScan};

use crate::details::{self, Selected};
use crate::rows::{Kind, Rows};
use crate::{Scan, Search};

/// How often to look at what a scan is doing.
const POLL: Duration = Duration::from_millis(100);

/// How many warnings to show after a scan.
const MOST_WARNINGS: usize = 5;

/// The table, its filters, and details about one thing in it.
pub struct MainWindow {
    engine: Engine,
    library: Arc<Library>,
    /// How often each problem occurs, in the order of [`ProblemKind::ALL`].
    counts: [usize; ProblemKind::ALL.len()],
    /// Whether to list tracks instead of albums.
    shows_tracks: bool,
    problem: Option<ProblemKind>,
    search: Entity<InputState>,
    table: Entity<TableState<Rows>>,
    selected: Option<Selected>,
    is_loading: bool,
    scan: Option<CurrentScan>,
    message: Option<Message>,
    _subscriptions: [Subscription; 2],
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
        let table = cx.new(|cx| TableState::new(Rows::default(), window, cx).col_selectable(false));
        let subscriptions = [
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.update_rows(cx);
                }
            }),
            cx.subscribe(&table, Self::on_table_event),
        ];
        let mut this = Self {
            engine,
            library: Arc::default(),
            counts: Default::default(),
            shows_tracks: false,
            problem: None,
            search,
            table,
            selected: None,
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
        match self.problem {
            Some(ProblemKind::Unreadable) => Kind::Unreadable,
            _ if self.shows_tracks => Kind::Track,
            _ => Kind::Album,
        }
    }

    /// Puts whatever matches the filters into the table.
    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let found = self.library.find(Filter {
            text: &self.search.read(cx).value(),
            problem: self.problem,
        });
        let kind = self.row_kind();
        let positions = match kind {
            Kind::Album => found.albums,
            Kind::Track => found.tracks,
            Kind::Unreadable => found.unreadable,
        };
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
            if !table.delegate().positions.is_empty() {
                table.scroll_to_row(0, cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    fn show_tracks(&mut self, shows_tracks: bool, cx: &mut Context<Self>) {
        self.shows_tracks = shows_tracks;
        if self.problem == Some(ProblemKind::Unreadable) {
            self.problem = None;
        }
        self.update_rows(cx);
    }

    fn filter_problem(&mut self, problem: Option<ProblemKind>, cx: &mut Context<Self>) {
        self.problem = problem;
        self.update_rows(cx);
    }

    /// Gets the library from the index, without blocking the window.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.is_loading = true;
        let engine = self.engine.clone();
        let library = cx.background_spawn(async move { engine.library() });
        cx.spawn(async move |this, cx| {
            let library = library.await;
            // If the window is gone, nobody needs it.
            let _ = this.update(cx, |this, cx| this.on_loaded(library, cx));
        })
        .detach();
        cx.notify();
    }

    fn on_loaded(&mut self, library: Result<Library, Error>, cx: &mut Context<Self>) {
        self.is_loading = false;
        match library {
            Ok(library) => {
                self.selected = self
                    .selected
                    .and_then(|selected| find_again(selected, &self.library, &library));
                self.counts = ProblemKind::ALL.map(|kind| library.count(kind));
                self.library = Arc::new(library);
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
        let kind = self.row_kind();
        h_flex()
            .p_2()
            .gap_2()
            .child(
                ToggleGroup::new("kind")
                    .segmented()
                    .outline()
                    .single()
                    .child(
                        Toggle::new("albums")
                            .label("Albums")
                            .checked(kind == Kind::Album),
                    )
                    .child(
                        Toggle::new("tracks")
                            .label("Tracks")
                            .checked(kind == Kind::Track),
                    )
                    .on_click(cx.listener(|this, checked: &Vec<bool>, _, cx| {
                        // Clicking the current one unchecks it. Just stay there.
                        if let Some(index) = checked.iter().position(|&checked| checked) {
                            this.show_tracks(index == 1, cx);
                        }
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&self.search).id("search").cleanable(true)),
            )
            .child(
                Button::new("scan")
                    .label("Scan")
                    .tooltip("Look for new and changed files")
                    .loading(self.scan.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.start_scan(cx))),
            )
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let filters = ProblemKind::ALL.iter().zip(self.counts);
        let filters = filters.map(|(&kind, number)| {
            Toggle::new(kind.name())
                .label(format!("{} {number}", title(kind)))
                .tooltip(format!(
                    "{}: {}",
                    count(number, kind.counts()),
                    kind.meaning()
                ))
                .checked(self.problem == Some(kind))
                .small()
                .outline()
                .on_click(cx.listener(move |this, &is_checked: &bool, _, cx| {
                    this.filter_problem(is_checked.then_some(kind), cx);
                }))
        });
        h_flex()
            .px_2()
            .pb_2()
            .gap_2()
            .flex_wrap()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Problems"),
            )
            .children(filters)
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
        let shown: SharedString = count(rows.positions.len(), thing).into();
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

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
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
        h_resizable("content")
            .child(
                resizable_panel().size_range(px(300.)..px(10_000.)).child(
                    DataTable::new(&self.table)
                        .bordered(false)
                        .accessibility_label("Library"),
                ),
            )
            .child(
                resizable_panel()
                    .size(px(460.))
                    .size_range(px(280.)..px(900.))
                    .fixed()
                    .child(details::render(&self.library, self.selected, cx)),
            )
            .into_any_element()
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Some Wayland desktops, like GNOME, leave the title bar to the app.
        let needs_title_bar = matches!(window.window_decorations(), Decorations::Client { .. });
        let border = cx.theme().border;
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
            .child(self.render_toolbar(cx))
            .child(self.render_filters(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_b_1()
                    .border_color(border)
                    .child(self.render_content(cx)),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.render_status(cx)),
            )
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

/// What a filter button is called.
const fn title(kind: ProblemKind) -> &'static str {
    match kind {
        ProblemKind::Lyrics => "Lyrics",
        ProblemKind::Cover => "Cover",
        ProblemKind::MusicBrainz => "MusicBrainz",
        ProblemKind::Format => "Format",
        ProblemKind::Tags => "Tags",
        ProblemKind::Unreadable => "Unreadable",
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
