//! Clicks around in the real window, without showing it.

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::thread;
use std::time::Duration;

use gpui_kit::base::Root;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::table::TableState;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    App, AppContext, Context, Entity, ExternalPaths, FileDropEvent, InputEvent, MouseButton, Role,
    ScrollDelta, TestAppContext, Window, WindowHandle, point, px, size,
};
use image::{ImageFormat, Rgb, RgbImage};
use recension_engine::Engine;
use recension_engine::config::{self, Config, FirstPage, Folders};
use recension_engine::core::library::AlbumOrder;
use recension_engine::core::problem::ProblemKind;
use recension_engine::core::tags::Key;
use recension_engine::scan::Options;
use recension_testkit::flac::Flac;
use recension_testkit::musicbrainz::{self, SECOND, save_answers};
use tempfile::TempDir;

use crate::info::Selected;
use crate::main_window::MainWindow;
use crate::rows::Rows;
use crate::sidebar::Page;
use crate::welcome::Welcome;

struct Setup {
    folder: TempDir,
    folders: Folders,
    engine: Engine,
}

/// Two albums and a broken file. The first album has everything it needs.
fn setup() -> Setup {
    let folder = TempDir::new().unwrap();
    let music = folder.path().join("music");
    write(
        &music.join("Homogenic/1.flac"),
        &song("Björk", "Homogenic", "Hunter"),
    );
    write(
        &music.join("Homogenic/2.flac"),
        &song("Björk", "Homogenic", "Jóga"),
    );
    write(
        &music.join("Homogenic/1.lrc"),
        b"[00:01.00]If travel is searching",
    );
    write(
        &music.join("Homogenic/2.lrc"),
        b"[00:01.00]All these accidents",
    );
    write(&music.join("Homogenic/cover.jpg"), b"");
    write(
        &music.join("Dummy/1.flac"),
        &song("Portishead", "Dummy", "Roads"),
    );
    write(&music.join("broken.flac"), b"nonsense");
    let home = |name: &str| (name == "HOME").then(|| folder.path().into());
    let folders = Folders::from_vars(home).unwrap();
    let file = folders.config_file();
    write(&file, format!("library = '{}'", music.display()).as_bytes());
    let config = Config::load(&file, &folders).unwrap();
    Setup {
        engine: Engine::new(config).unwrap(),
        folders,
        folder,
    }
}

fn song(artist: &str, album: &str, title: &str) -> Vec<u8> {
    Flac::default().comments(tags(artist, album, title)).build()
}

fn tags(artist: &str, album: &str, title: &str) -> [String; 6] {
    [
        format!("ARTIST={artist}"),
        format!("ALBUM={album}"),
        format!("TITLE={title}"),
        "TRACKNUMBER=1".to_owned(),
        "MUSICBRAINZ_TRACKID=recording".to_owned(),
        format!("MUSICBRAINZ_ALBUMID={album}"),
    ]
}

fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// The window, and what a test wants from it.
struct Tester<'a> {
    cx: &'a mut TestAppContext,
    window: WindowHandle<Root>,
    view: Entity<MainWindow>,
}

impl<'a> Tester<'a> {
    fn open(setup: &Setup, cx: &'a mut TestAppContext) -> Self {
        Self::open_with_height(setup, 800., cx)
    }

    /// With enough height, a long page needs no scrolling.
    fn open_with_height(setup: &Setup, height: f32, cx: &'a mut TestAppContext) -> Self {
        cx.update(crate::init);
        let mut view = None;
        let window = cx.open_window(
            size(px(1280.), px(height)),
            |window: &mut Window, cx: &mut Context<Root>| {
                let main = cx.new(|cx| {
                    MainWindow::new(setup.engine.clone(), setup.folders.clone(), window, cx)
                });
                view = Some(main.clone());
                Root::new(main, window, cx)
            },
        );
        cx.run_until_parked();
        Self {
            cx,
            window,
            view: view.unwrap(),
        }
    }

    fn with<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let act = |_, window: &mut Window, cx: &mut App| {
            window.render_frame(cx);
            act(window, cx)
        };
        let result = self.cx.update_window(self.window.into(), act).unwrap();
        self.cx.run_until_parked();
        result
    }

    fn click(&mut self, id: &'static str) {
        self.with(|window, cx| window.click(id, cx));
    }

    /// Clicks on a page in the sidebar.
    fn go_to(&mut self, page: &str) {
        self.with(|window, cx| {
            let items = window.find_all_by_role(Role::TreeItem);
            let item = items.iter().find(|item| item.label() == Some(page));
            let center = item.expect("a page").bounds().center();
            window.pointer_down(center, MouseButton::Left, cx);
            window.pointer_up(center, MouseButton::Left, cx);
        });
    }

    /// The albums on the shelf that are in sight.
    fn shelf(&mut self) -> Vec<String> {
        self.with(|window, _| {
            let albums = (0..100_usize).filter_map(|index| window.try_find(("album", index)));
            let mut albums: Vec<_> = albums.collect();
            albums.sort_by(|a, b| {
                let key = |origin: gpui_kit::Point<gpui_kit::Pixels>| {
                    (f32::from(origin.y) as i32, f32::from(origin.x) as i32)
                };
                key(a.bounds().origin).cmp(&key(b.bounds().origin))
            });
            let titles = albums.iter().map(|album| album.label().unwrap_or_default());
            titles.map(str::to_owned).collect()
        })
    }

    fn has(&mut self, id: &'static str) -> bool {
        self.with(|window, _| window.try_find(id).is_some())
    }

    fn label(&mut self, id: &'static str) -> String {
        self.with(|window, _| window.find(id).label().unwrap_or_default().to_owned())
    }

    fn table(&mut self) -> Entity<TableState<Rows>> {
        self.cx.read(|cx| self.view.read(cx).table().clone())
    }

    /// The text of the table.
    fn rows(&mut self) -> Vec<String> {
        use gpui_kit::component::table::TableDelegate;
        let table = self.table();
        self.cx.read(|cx| {
            let rows = table.read(cx).delegate();
            let count = rows.rows_count(cx);
            let labels = (0..count).map(|row| rows.row_label(row, cx).unwrap().to_string());
            labels.collect()
        })
    }

    fn select_row(&mut self, row: usize) {
        let table = self.table();
        self.with(|_, cx| table.update(cx, |table, cx| table.set_selected_row(row, cx)));
    }

    fn selected(&mut self) -> Option<Selected> {
        self.cx.read(|cx| self.view.read(cx).selected())
    }

    /// Waits for a scan, which runs on a real thread, and the reload after it.
    fn wait_for_scan(&mut self) {
        for _ in 0..500 {
            thread::sleep(Duration::from_millis(10));
            self.cx.executor().advance_clock(Duration::from_millis(100));
            self.cx.run_until_parked();
            if self.cx.read(|cx| self.view.read(cx).is_idle()) {
                return;
            }
        }
        panic!("the scan doesn't end");
    }
}

fn scanned() -> Setup {
    let setup = setup();
    setup.engine.scan(Options::default()).finish().unwrap();
    setup
}

const HOMOGENIC: &str = "Homogenic, Björk, 2, FLAC 16/44.1";
const DUMMY: &str = "Dummy, Portishead, 1, FLAC 16/44.1, no cover, no lyrics";

#[gpui_kit::test]
fn lists_albums_tracks_and_unreadable_files(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup, cx);
    assert_eq!(tester.rows(), [HOMOGENIC, DUMMY]);
    assert_eq!(tester.label("shown"), "2 albums");

    tester.go_to("Tracks");
    assert_eq!(tester.rows().len(), 3);
    assert_eq!(tester.rows()[0], "Björk, Homogenic, Hunter, 0:01");

    // Clicking it again changes nothing.
    tester.go_to("Tracks");
    assert_eq!(tester.label("shown"), "3 tracks");

    tester.go_to("Unreadable");
    assert_eq!(tester.selected(), Some(Selected::Unreadable(0)));
    assert_eq!(tester.label("shown"), "1 unreadable file");
    tester.go_to("Albums");
    assert_eq!(tester.rows(), [HOMOGENIC, DUMMY]);
}

#[gpui_kit::test]
fn goes_through_problems_one_by_one(cx: &mut TestAppContext) {
    let setup = setup();
    let music = setup.folder.path().join("music");
    write(
        &music.join("Third/1.flac"),
        &song("Portishead", "Third", "Silence"),
    );
    setup.engine.scan(Options::default()).finish().unwrap();
    let mut tester = Tester::open(&setup, cx);
    tester.go_to("Lyrics");
    // The first one is selected right away.
    let dummy = Some(Selected::Album(1));
    let third = Some(Selected::Album(2));
    assert_eq!(tester.selected(), dummy);
    assert_eq!(tester.label("queue-position"), "1 of 2");
    let problem = tester.with(|window, _| {
        let track = window.find(("track-to-fix", 0_usize));
        track.label().unwrap_or_default().to_owned()
    });
    assert_eq!(problem, "No lyrics");

    tester.click("next");
    assert_eq!(tester.selected(), third);
    // It's the last one.
    tester.click("next");
    assert_eq!(tester.selected(), third);
    tester.click("previous");
    assert_eq!(tester.selected(), dummy);
    tester.with(|window, cx| window.click(("queue", 1_usize), cx));
    assert_eq!(tester.selected(), third);
    tester.with(|window, cx| window.press("up", cx));
    assert_eq!(tester.selected(), dummy);

    // Another problem starts with the same album if it has that too.
    tester.click("next");
    tester.go_to("Covers");
    assert_eq!(tester.selected(), third);
    tester.click("show-in-albums");
    assert_eq!(tester.shelf().len(), 3);
    assert_eq!(tester.selected(), third);

    tester.go_to("Format");
    assert!(tester.has("nothing-to-fix"));
}

#[gpui_kit::test]
fn combines_search_and_problems(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup, cx);
    tester.go_to("Lyrics");
    assert_eq!(tester.selected(), Some(Selected::Album(1)));
    tester.with(|window, cx| {
        window.press("ctrl-f", cx);
        window.input("bjork", cx);
    });
    assert!(tester.has("nothing-to-fix"));
    tester.go_to("Albums");
    assert_eq!(tester.rows(), [HOMOGENIC]);
}

#[gpui_kit::test]
fn shows_the_albums_of_an_artist(cx: &mut TestAppContext) {
    let setup = setup();
    let music = setup.folder.path().join("music");
    let tags = [
        "ARTIST=Björk feat. Tricky",
        "ARTISTS=Björk",
        "ARTISTS=Tricky",
        "ALBUMARTIST=Björk",
        "ALBUM=Post",
        "TITLE=Headphones",
        "DATE=1995",
    ];
    let guest = Flac::default().comments(tags).build();
    write(&music.join("Post/1.flac"), &guest);
    setup.engine.scan(Options::default()).finish().unwrap();
    let mut tester = Tester::open(&setup, cx);
    // This goes to the artist of the selected album.
    tester.with(|window, cx| window.click(("album", 2_usize), cx));
    tester.go_to("Artists");
    assert_eq!(tester.shelf(), ["Dummy"]);
    assert_eq!(tester.label("shown"), "2 artists");
    tester.with(|window, cx| window.click(("artist-row", 0_usize), cx));
    assert_eq!(tester.shelf(), ["Post", "Homogenic"]);
    assert_eq!(tester.selected(), Some(Selected::Album(0)));
    tester.with(|window, cx| window.click(("artist-row", 1_usize), cx));
    assert_eq!(tester.shelf(), ["Dummy"]);
    assert_eq!(tester.selected(), Some(Selected::Album(2)));

    // Portishead stays selected, although there are more artists now.
    tester.click("track-artists");
    assert_eq!(tester.label("shown"), "3 artists");
    assert_eq!(tester.shelf(), ["Dummy"]);
    tester.with(|window, cx| window.press("ctrl-f", cx));
    tester.with(|window, cx| window.input("tricky", cx));
    assert_eq!(tester.label("shown"), "1 artist");
    assert_eq!(tester.shelf(), ["Post"]);
}

#[gpui_kit::test]
fn starts_with_the_chosen_page(cx: &mut TestAppContext) {
    let mut setup = scanned();
    let mut config = setup.engine.config().clone();
    config.first_page = FirstPage::ToFix;
    setup.engine = Engine::new(config).unwrap();
    let mut tester = Tester::open(&setup, cx);
    // Every kind that occurs does so once, and lyrics come first.
    assert!(tester.has("to-fix"));
    assert_eq!(
        tester.cx.read(|cx| tester.view.read(cx).page),
        Page::ToFix(ProblemKind::Lyrics)
    );
}

#[gpui_kit::test]
fn shows_details(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup, cx);
    tester.select_row(0);
    assert_eq!(tester.selected(), Some(Selected::Album(0)));
    tester.with(|window, cx| window.click(("album-track", 1_usize), cx));
    assert_eq!(tester.selected(), Some(Selected::Track(1)));
    tester.click("show-album");
    assert_eq!(tester.selected(), Some(Selected::Album(0)));

    tester.go_to("Unreadable");
    assert_eq!(tester.selected(), Some(Selected::Unreadable(0)));
}

#[gpui_kit::test]
fn scans_an_empty_index(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = Tester::open(&setup, cx);
    assert_eq!(tester.rows(), [""; 0]);
    tester.click("first-scan");
    tester.wait_for_scan();
    assert_eq!(tester.rows(), [HOMOGENIC, DUMMY]);
    assert_eq!(tester.label("message"), "7 files: 7 new, 0 changed, 0 gone");
}

/// A new album in front moves the others down.
#[gpui_kit::test]
fn a_scan_keeps_the_selection(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup, cx);
    tester.select_row(1);
    let music = setup.folder.path().join("music");
    write(
        &music.join("New/1.flac"),
        &song("Aphex Twin", "Drukqs", "Avril 14th"),
    );
    tester.with(|window, cx| window.press("f5", cx));
    tester.wait_for_scan();
    assert_eq!(tester.rows()[2], DUMMY);
    assert_eq!(tester.selected(), Some(Selected::Album(2)));

    fs::remove_dir_all(music.join("Dummy")).unwrap();
    tester.click("scan");
    tester.wait_for_scan();
    assert_eq!(tester.selected(), None);
}

#[gpui_kit::test]
fn a_failed_scan_keeps_the_library(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup, cx);
    fs::rename(
        setup.folder.path().join("music"),
        setup.folder.path().join("unmounted"),
    )
    .unwrap();
    tester.click("scan");
    tester.wait_for_scan();
    assert!(
        tester
            .label("message")
            .starts_with("couldn't read the library's folder")
    );
    assert_eq!(tester.rows(), [HOMOGENIC, DUMMY]);
}

#[gpui_kit::test]
fn the_shelf_shows_the_same_albums_as_the_table(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup, cx);
    assert_eq!(tester.shelf(), ["Homogenic", "Dummy"]);

    tester.click("table-view");
    assert_eq!(tester.shelf(), [""; 0]);
    tester.select_row(1);
    assert_eq!(tester.selected(), Some(Selected::Album(1)));

    // The table marks what the shelf had selected.
    tester.click("shelf-view");
    tester.with(|window, cx| window.click(("album", 0_usize), cx));
    tester.click("table-view");
    let table = tester.table();
    assert_eq!(tester.cx.read(|cx| table.read(cx).selected_row()), Some(0));
    tester.select_row(1);

    tester.click("shelf-view");
    // Clicking it again changes nothing.
    tester.click("shelf-view");
    assert_eq!(tester.shelf(), ["Homogenic", "Dummy"]);
    assert_eq!(tester.selected(), Some(Selected::Album(1)));
}

#[gpui_kit::test]
fn albums_can_be_sorted(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup, cx);
    let view = tester.view.clone();
    tester.with(|_, cx| view.update(cx, |view, cx| view.sort(AlbumOrder::Title, cx)));
    assert_eq!(tester.shelf(), ["Dummy", "Homogenic"]);
    assert_eq!(tester.rows(), [DUMMY, HOMOGENIC]);
    // The positions in the library stay the same.
    tester.with(|window, cx| window.click(("album", 1_usize), cx));
    assert_eq!(tester.selected(), Some(Selected::Album(1)));
}

#[gpui_kit::test]
fn the_shelf_follows_the_arrow_keys(cx: &mut TestAppContext) {
    let setup = setup();
    let music = setup.folder.path().join("music");
    for number in 0..20 {
        let title = format!("Album {number:02}");
        write(
            &music.join(&title).join("1.flac"),
            &song("Aphex Twin", &title, "Song"),
        );
    }
    setup.engine.scan(Options::default()).finish().unwrap();
    let mut tester = Tester::open(&setup, cx);
    // 1280 pixels, without the sidebar, the page on the right and the margins,
    // fit four covers of 140 and the gaps between them.
    tester.with(|window, cx| window.click(("album", 0_usize), cx));
    let mut press = |key: &'static str| {
        tester.with(|window, cx| window.press(key, cx));
        tester.selected()
    };
    assert_eq!(press("right"), Some(Selected::Album(1)));
    assert_eq!(press("down"), Some(Selected::Album(5)));
    assert_eq!(press("left"), Some(Selected::Album(4)));
    assert_eq!(press("up"), Some(Selected::Album(0)));
    assert_eq!(press("up"), Some(Selected::Album(0)));
    assert_eq!(press("left"), Some(Selected::Album(0)));
    assert_eq!(press("end"), Some(Selected::Album(21)));
    assert_eq!(press("down"), Some(Selected::Album(21)));
    assert!(tester.shelf().contains(&"Dummy".to_owned()));
    assert!(!tester.shelf().contains(&"Album 00".to_owned()));
}

#[gpui_kit::test]
fn loads_covers(cx: &mut TestAppContext) {
    let setup = setup();
    let mut png = Vec::new();
    RgbImage::from_pixel(600, 600, Rgb([200, 30, 30]))
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .unwrap();
    let music = setup.folder.path().join("music");
    write(&music.join("Homogenic/cover.jpg"), &png);
    setup.engine.scan(Options::default()).finish().unwrap();
    let mut tester = Tester::open(&setup, cx);
    tester.shelf();
    let ready = |tester: &mut Tester| {
        tester
            .cx
            .read(|cx| tester.view.read(cx).covers.read(cx).ready())
    };
    assert_eq!(ready(&mut tester), 1);
    // The page on the right needs a larger one.
    tester.with(|window, cx| window.click(("album", 0_usize), cx));
    tester.shelf();
    assert_eq!(ready(&mut tester), 2);
}

#[gpui_kit::test]
fn the_info_page_has_tabs(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup, cx);
    assert!(!tester.has("heading"));
    tester.with(|window, cx| window.click(("album", 0_usize), cx));
    let has_track = |tester: &mut Tester| {
        tester.with(|window, _| window.try_find(("album-track", 0_usize)).is_some())
    };
    assert!(has_track(&mut tester));
    tester.click("Tags");
    assert!(!has_track(&mut tester));
    tester.click("Files");
    assert!(!has_track(&mut tester));
    tester.click("Tracks");
    assert!(has_track(&mut tester));

    // A track has no list of tracks.
    tester.with(|window, cx| window.click(("album-track", 0_usize), cx));
    assert!(!tester.has("Tracks"));
    assert!(tester.has("Tags"));
}

#[gpui_kit::test]
fn saves_settings(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup, cx);
    tester.click("settings");
    assert!(!tester.has("search"));
    tester.with(|window, cx| {
        let down = ScrollDelta::Pixels(point(px(0.), px(-900.)));
        window.scroll("trash-them", down, cx);
    });
    tester.click("dark");
    let is_dark = tester.cx.read(|cx| cx.theme().is_dark());
    assert!(is_dark);
    tester.click("last");
    // Clicking the current one again changes nothing.
    tester.click("last");
    tester.go_to("Tracks");

    let load = || Config::load(&setup.folders.config_file(), &setup.folders).unwrap();
    assert_eq!(load().theme, config::Theme::Dark);
    let engine = Engine::new(load()).unwrap();
    assert_eq!(engine.first_page(), FirstPage::Tracks);
}

#[gpui_kit::test]
fn changes_the_music_folder(cx: &mut TestAppContext) {
    let setup = scanned();
    let other = setup.folder.path().join("other");
    write(
        &other.join("Drukqs/1.flac"),
        &song("Aphex Twin", "Drukqs", "Avril 14th"),
    );
    let mut tester = Tester::open(&setup, cx);
    tester.click("settings");

    tester.click("choose-folder");
    tester.cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        Some(vec![setup.folder.path().join("missing")])
    });
    tester.cx.run_until_parked();
    assert!(
        tester
            .label("folder-error")
            .starts_with("There's no folder at")
    );

    tester.click("choose-folder");
    tester
        .cx
        .simulate_path_prompt_response(|_| Some(vec![other.clone()]));
    tester.cx.run_until_parked();
    assert!(!tester.has("folder-error"));
    tester.wait_for_scan();
    tester.go_to("Albums");
    assert_eq!(tester.shelf(), ["Drukqs"]);
}

/// A window with a folder for the lossy copy, on its page.
fn open_lossy<'a>(setup: &Setup, cx: &'a mut TestAppContext) -> Tester<'a> {
    let copy = setup.folder.path().join("copy");
    fs::create_dir_all(&copy).unwrap();
    let mut tester = Tester::open(setup, cx);
    tester.click("lossy-copy");
    tester.click("choose-lossy-folder");
    tester
        .cx
        .simulate_path_prompt_response(|_| Some(vec![copy]));
    tester.cx.run_until_parked();
    tester
}

#[gpui_kit::test]
fn updates_the_lossy_copy(cx: &mut TestAppContext) {
    let setup = setup();
    let music = setup.folder.path().join("music");
    let hunter = [
        "ARTIST=Björk",
        "ALBUM=Homogenic",
        "TITLE=Hunter",
        "TRACKNUMBER=1",
        "MUSICBRAINZ_TRACKID=recording",
        "MUSICBRAINZ_ALBUMID=Homogenic",
    ];
    let hunter = Flac::default().comments(hunter).sound(&[0; 4096]).build();
    write(&music.join("Homogenic/1.flac"), &hunter);
    let copy = setup.folder.path().join("copy");
    write(&copy.join("holiday.txt"), b"mine");
    let mut tester = open_lossy(&setup, cx);
    let config = Config::load(&setup.folders.config_file(), &setup.folders).unwrap();
    assert_eq!(config.lossy_copy.as_deref(), Some(copy.as_path()));

    tester.click("plan-lossy");
    tester.wait_for_scan();
    let lines = lines_of(&mut tester, "lossy-line");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Trash holiday.txt")),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"Encode Homogenic/1.opus".to_owned()),
        "{lines:?}"
    );
    // So far it's only a plan.
    assert_eq!(fs::read_dir(&copy).unwrap().count(), 1);
    // It has scanned the library on the way.
    tester.go_to("Albums");
    assert_eq!(tester.rows(), [HOMOGENIC, DUMMY]);
    tester.click("lossy-copy");

    tester.click("drop-lossy");
    assert!(!tester.has("run-lossy"));
    assert!(copy.join("holiday.txt").exists());

    tester.click("plan-lossy");
    tester.wait_for_scan();
    tester.click("run-lossy");
    if tester.has("run-lossy") {
        // The only file there goes away, which looks wrong enough to ask again.
        assert!(copy.join("holiday.txt").exists());
        tester.click("run-lossy");
    }
    tester.wait_for_scan();
    let status = tester.label("lossy-status");
    assert!(status.contains("1 encoded"), "{status}");
    assert!(copy.join("Homogenic/1.opus").exists());
    assert!(!copy.join("holiday.txt").exists());
    // This is the trash of this test, not of whoever runs it.
    let trashed = setup.folders.data().join("Trash/files/holiday.txt");
    assert_eq!(fs::read(trashed).unwrap(), b"mine");
    let lines = lines_of(&mut tester, "lossy-line");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Trashed holiday.txt")),
        "{lines:?}"
    );

    // The other songs in this test have no sound in them.
    let failed = |line: &String| line.starts_with("Failed Homogenic/2.");
    assert!(lines.iter().any(failed), "{lines:?}");

    // What failed is still to do, but the rest isn't.
    tester.click("plan-lossy");
    tester.wait_for_scan();
    let lines = lines_of(&mut tester, "lossy-line");
    let has = |line: &str| lines.iter().any(|other| other == line);
    assert!(has("Encode Homogenic/2.opus"), "{lines:?}");
    assert!(!has("Encode Homogenic/1.opus"), "{lines:?}");
}

#[gpui_kit::test]
fn asks_again_before_removing_a_lot(cx: &mut TestAppContext) {
    let setup = setup();
    let music = setup.folder.path().join("music");
    let copy = setup.folder.path().join("copy");
    for index in 0..20 {
        write(&music.join(format!("Old/{index}.mp3")), b"nonsense");
        write(&copy.join(format!("{index}.txt")), b"mine");
    }
    let mut tester = open_lossy(&setup, cx);
    tester.click("plan-lossy");
    tester.wait_for_scan();
    assert!(tester.with(|window, _| window.try_find(("lossy-details", 0_usize)).is_some()));
    tester.click("run-lossy");
    assert!(tester.cx.read(|cx| tester.view.read(cx).is_idle()));
    assert!(copy.join("0.txt").exists());
    tester.click("run-lossy");
    tester.wait_for_scan();
    assert!(!copy.join("0.txt").exists());
}

#[gpui_kit::test]
fn a_new_bitrate_drops_the_plan(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = open_lossy(&setup, cx);
    tester.click("plan-lossy");
    tester.wait_for_scan();
    assert!(tester.has("run-lossy"));
    tester.click("settings");
    tester.click("kbit-128");
    tester.click("lossy-copy");
    assert!(!tester.has("run-lossy"));
    let config = Config::load(&setup.folders.config_file(), &setup.folders).unwrap();
    assert_eq!(config.lossy_bitrate, 128);
}

/// Homogenic without a release ID, and two editions of it that fit equally well.
fn open_unmatched<'a>(setup: &Setup, cx: &'a mut TestAppContext) -> Tester<'a> {
    let music = setup.folder.path().join("music");
    for (index, song) in musicbrainz::album(&["Hunter", "Jóga"]).iter().enumerate() {
        write(&music.join(format!("Homogenic/{}.flac", index + 1)), song);
    }
    save_answers(&setup.folder.path().join(".cache/recension/musicbrainz"));
    setup.engine.scan(Options::default()).finish().unwrap();
    let mut tester = Tester::open(setup, cx);
    tester.go_to("MusicBrainz IDs");
    tester
}

#[gpui_kit::test]
fn finds_releases_and_asks_about_close_calls(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = open_unmatched(&setup, cx);
    assert_eq!(tester.label("pick"), "Not searched yet");
    assert!(!tester.has("confirm-release"));

    tester.click("find-releases");
    tester.wait_for_scan();
    assert!(tester.label("pick").starts_with("1997-09-22, US, CD"));
    let verdict = tester.label("pick-verdict");
    assert_eq!(verdict, "Check this: 2 editions fit equally well");

    tester.click("confirm-release");
    assert_eq!(tester.label("pick-verdict"), "Chosen by you");
    assert!(!tester.has("confirm-release"));
}

#[gpui_kit::test]
fn changes_the_release(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = open_unmatched(&setup, cx);
    tester.click("change-release");
    tester.wait_for_scan();
    let status = tester.label("release-status");
    assert_eq!(status, "Check this: 2 editions fit equally well");
    tester.with(|window, _| {
        let track = window.find(("release-track", 0_usize));
        assert_eq!(track.label(), Some("Hunter, 0.0 s apart"));
        assert_eq!(window.find("Date").label(), Some("1997-09-22"));
    });

    // The other edition.
    tester.with(|window, cx| window.click(("edition", 1_usize), cx));
    tester.click("use-release");
    assert!(tester.label("pick").starts_with("1997-09-22, JP, CD"));
    assert_eq!(tester.label("pick-verdict"), "Chosen by you");

    // Looking at it again starts with the choice, and it can be undone.
    tester.click("change-release");
    tester.wait_for_scan();
    assert_eq!(tester.label("release-status"), "Chosen by you");
    tester.click("forget-release");
    tester.wait_for_scan();
    assert!(!tester.has("forget-release"));
    tester.click("leave-release");
    assert!(tester.label("pick").starts_with("1997-09-22, US, CD"));
}

#[gpui_kit::test]
fn takes_a_link_to_a_release(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = open_unmatched(&setup, cx);
    tester.click("change-release");
    tester.wait_for_scan();
    tester.click("look-up");
    let link = format!("https://musicbrainz.org/release/{SECOND}");
    tester.with(|window, cx| window.input(&link, cx));
    tester.click("look-up-release");
    tester.wait_for_scan();
    tester.with(|window, _| {
        let label = window.find(("edition", 0_usize));
        assert!(label.label().unwrap().starts_with("1997-09-22, JP"));
    });
    let status = tester.label("release-status");
    assert_eq!(status, "This is from your link");
    // Only looking doesn't choose it.
    tester.click("leave-release");
    assert!(tester.label("pick").starts_with("1997-09-22, US, CD"));
}

/// New music, and a library with one song.
fn open_import<'a>(setup: &Setup, cx: &'a mut TestAppContext) -> Tester<'a> {
    let music = setup.folder.path().join("music");
    fs::remove_dir_all(music.join("Homogenic")).unwrap();
    save_answers(&setup.folder.path().join(".cache/recension/musicbrainz"));
    musicbrainz::write_new_album(&setup.folder.path().join("new/Homogenic"));
    setup.engine.scan(Options::default()).finish().unwrap();
    Tester::open(setup, cx)
}

/// Drops the new music onto the window, and finds its releases.
fn drop_new_music(setup: &Setup, tester: &mut Tester) {
    let folder = setup.folder.path().join("new");
    tester.with(|window, cx| {
        let position = point(px(600.), px(400.));
        let paths = ExternalPaths([folder].into_iter().collect());
        for event in [
            FileDropEvent::Entered { position, paths },
            FileDropEvent::Pending { position },
            FileDropEvent::Submit { position },
        ] {
            window.dispatch_event(event.to_platform_input(), cx);
        }
    });
    tester.wait_for_scan();
}

fn lines_of(tester: &mut Tester, id: &'static str) -> Vec<String> {
    tester.with(|window, _| {
        let lines = (0..100_usize).map_while(|index| window.try_find((id, index)));
        let labels = lines.map(|line| line.label().unwrap_or_default().trim().to_owned());
        labels.collect()
    })
}

#[gpui_kit::test]
fn imports_dropped_folders(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = open_import(&setup, cx);
    drop_new_music(&setup, &mut tester);
    assert_eq!(tester.label("import-status"), "1 of 1 album, 2 songs");

    tester.click("find-import");
    tester.wait_for_scan();
    let status = tester.label("match-status");
    assert_eq!(status, "Check this: 2 editions fit equally well");
    tester.with(|window, cx| window.click(("edition", 1_usize), cx));
    tester.wait_for_scan();
    assert_eq!(tester.label("match-status"), "Chosen by you");

    tester.click("import-next");
    assert_eq!(tester.label("tag-ARTIST-all"), "Björk");
    assert!(!tester.has("tag-MEDIA-all"));
    tester.click("show-new-tags");
    assert_eq!(tester.label("tag-MEDIA-all"), "CD");
    tester.click("keep-ARTIST-all");
    assert_eq!(tester.label("tag-ARTIST-all"), "Stays the same");
    tester.with(|window, cx| {
        let down = ScrollDelta::Pixels(point(px(0.), px(-2000.)));
        window.scroll("tag-ARTIST-all", down, cx);
    });
    assert_eq!(tester.label("leftover-COMMENT"), "Stays the same");
    tester.click("remove-COMMENT");
    assert_eq!(tester.label("leftover-COMMENT"), "Removed");

    // Going back doesn't forget anything.
    tester.click("import-back");
    tester.click("import-back");
    tester.click("find-import");
    assert_eq!(tester.label("match-status"), "Chosen by you");
    tester.click("import-next");
    tester.click("import-next");
    let plan = lines_of(&mut tester, "import-line");
    let song = "New Björk/Homogenic/01 - Hunter.flac from 0.flac, FLAC 16/44.1";
    assert_eq!(plan[..2], ["Homogenic", song], "{plan:?}");
    assert!(plan.last().unwrap().ends_with("rip.log"), "{plan:?}");
    let album = setup.folder.path().join("music/Björk/Homogenic");
    assert!(!album.exists());

    tester.click("run-import");
    tester.wait_for_scan();
    assert_eq!(tester.label("import-status"), "Imported 1 album");
    assert_eq!(fs::read_dir(&album).unwrap().count(), 5);
    let original = setup.folder.path().join("new/Homogenic/0.flac");
    assert!(original.exists());
    let library = setup.engine.library().unwrap();
    let tracks = library.tracks().iter();
    let track = tracks
        .map(|track| &track.track)
        .find(|track| track.path.starts_with("Björk"));
    let tags = &track.unwrap().tags;
    assert_eq!(tags.first(Key::Artist), Some("Bjork"));
    assert_eq!(tags.first(Key::AlbumId), Some(SECOND));
    assert_eq!(tags.named("COMMENT").next(), None);
    tester.click("import-to-albums");
    assert_eq!(tester.shelf(), ["Homogenic", "Dummy"]);
}

#[gpui_kit::test]
fn asks_before_importing(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = open_import(&setup, cx);
    // An album that's there already.
    write(
        &setup.folder.path().join("music/Björk/Old/1.flac"),
        &song("Björk", "Homogenic", "Hunter"),
    );
    drop_new_music(&setup, &mut tester);
    tester.click("find-import");
    tester.wait_for_scan();
    tester.click("confirm-match");
    // Finding real ones would go online.
    let view = tester.view.clone();
    let lyrics = ["[00:00.10]a", "[00:00.10]b"];
    tester.with(|_, cx| view.update(cx, |main, _| main.importing.ask_about_lyrics(lyrics)));
    tester.click("import-next");
    tester.click("import-next");
    let plan = lines_of(&mut tester, "import-line");
    assert!(
        plan.contains(&"Decide  it's already in the library".to_owned()),
        "{plan:?}"
    );
    assert!(
        plan.contains(&"Decide  which lyrics are right?".to_owned()),
        "{plan:?}"
    );
    assert!(!tester.has("run-import"));

    tester.click("import-back");
    tester.with(|window, _| {
        let songs = window.find(("duplicate", 4_usize));
        assert_eq!(songs.label(), Some("Songs: 2 / 1"));
    });
    tester.click("duplicate-replace");
    tester.with(|window, cx| {
        let down = ScrollDelta::Pixels(point(px(0.), px(-400.)));
        window.scroll("duplicate-replace", down, cx);
    });
    // Someone can change their mind.
    tester.click("lyrics-0-2");
    tester.click("lyrics-0-0");
    tester.click("import-next");
    let plan = lines_of(&mut tester, "import-line");
    let trash = "Trash Björk/Old/1.flac the new one replaces it".to_owned();
    assert!(plan.contains(&trash), "{plan:?}");
    tester.click("run-import");
    tester.wait_for_scan();
    let result = lines_of(&mut tester, "import-result");
    assert_eq!(result, ["Imported Homogenic"]);
    let lyrics = setup
        .folder
        .path()
        .join("music/Björk/Homogenic/01 - Hunter.lrc");
    assert_eq!(fs::read_to_string(lyrics).unwrap(), "[00:00.10]a");
    assert!(!setup.folder.path().join("music/Björk/Old/1.flac").exists());
    let trashed = setup.folders.data().join("Trash/files/1.flac");
    assert!(trashed.exists());
}

#[gpui_kit::test]
fn an_import_uses_new_settings(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = open_import(&setup, cx);
    drop_new_music(&setup, &mut tester);
    tester.click("find-import");
    tester.wait_for_scan();
    tester.click("import-next");
    tester.click("import-next");
    tester.click("settings");
    tester.click("trash-them");
    tester.click("name-template");
    tester.with(|window, cx| {
        window.press("ctrl-a", cx);
        window.input("New/$TrackTitle", cx);
        window.press("enter", cx);
    });
    tester.click("import");
    let plan = lines_of(&mut tester, "import-line");
    assert!(plan[1].starts_with("New New/Hunter.flac"), "{plan:?}");
    tester.click("run-import");
    tester.wait_for_scan();
    assert!(setup.folder.path().join("music/New/Hunter.flac").exists());
    let new = setup.folder.path().join("new/Homogenic");
    let left: Vec<_> = fs::read_dir(new).unwrap().collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[gpui_kit::test]
fn explains_why_a_folder_cannot_be_imported(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = open_import(&setup, cx);
    let new = setup.folder.path().join("new");
    fs::remove_dir_all(&new).unwrap();
    fs::create_dir(&new).unwrap();
    drop_new_music(&setup, &mut tester);
    let error = tester.label("import-error");
    assert_eq!(error, "There's no music in there");
    assert!(!tester.has("find-import"));
}

/// Without settings, the window asks for the folder first.
#[gpui_kit::test]
fn asks_for_the_music_folder(cx: &mut TestAppContext) {
    let setup = setup();
    fs::remove_file(setup.folders.config_file()).unwrap();
    cx.update(crate::init);
    let mut view = None;
    let window = cx.open_window(size(px(1280.), px(800.)), |window, cx| {
        let welcome = cx.new(|cx| Welcome::new(setup.folders.clone(), window, cx));
        view = Some(welcome.clone());
        Root::new(welcome, window, cx)
    });
    let welcome = view.unwrap();
    let act = |cx: &mut TestAppContext, act: fn(&mut Window, &mut App)| {
        let act = |_, window: &mut Window, cx: &mut App| {
            window.render_frame(cx);
            act(window, cx);
        };
        cx.update_window(window.into(), act).unwrap();
        cx.run_until_parked();
    };

    // The home in this test has no such folder.
    act(cx, |window, cx| window.click("start", cx));
    assert!(cx.read(|cx| welcome.read(cx).main.is_none()));
    act(cx, |window, _| {
        window.find("folder-error");
    });
    assert!(!setup.folders.config_file().exists());

    act(cx, |window, cx| window.click("choose-folder", cx));
    let music = setup.folder.path().join("music");
    cx.simulate_path_prompt_response(|_| Some(vec![music]));
    cx.run_until_parked();
    // It waits until the user is sure.
    assert!(cx.read(|cx| welcome.read(cx).main.is_none()));
    act(cx, |window, cx| window.click("start", cx));
    let mut tester = Tester {
        view: cx.read(|cx| welcome.read(cx).main.clone()).unwrap(),
        cx,
        window,
    };
    tester.wait_for_scan();
    assert_eq!(tester.shelf(), ["Homogenic", "Dummy"]);
}

#[gpui_kit::test]
fn converts_an_album(cx: &mut TestAppContext) {
    let setup = setup();
    let music = setup.folder.path().join("music");
    let loud = |title: &str| {
        let format = Flac {
            bit_depth: 24,
            ..Flac::default()
        };
        let tags = [format!("TITLE={title}"), format!("ALBUM={title}")];
        format.comments(tags).sound(&[70_000; 8192]).build()
    };
    let old = loud("A");
    write(&music.join("A/1.flac"), &old);
    write(&music.join("B/1.flac"), &loud("B"));
    setup.engine.scan(Options::default()).finish().unwrap();

    let mut tester = Tester::open(&setup, cx);
    tester.go_to("Lyrics");
    assert!(!tester.has("convert-album"));
    tester.go_to("Format");
    assert_eq!(tester.label("queue-position"), "1 of 2");
    tester.click("convert-all");
    tester.wait_for_scan();
    let status = tester.label("convert-status");
    assert!(
        status.starts_with("2 albums to convert: 2 songs"),
        "{status}"
    );
    tester.click("close-convert");

    tester.click("convert-album");
    tester.wait_for_scan();
    assert_eq!(
        lines_of(&mut tester, "convert-line"),
        [
            "A by unknown",
            "Convert 1 song: FLAC, 24-bit, 44.1 kHz, stereo → 16-bit, 44.1 kHz"
        ]
    );
    // So far it's only a plan.
    assert_eq!(fs::read(music.join("A/1.flac")).unwrap(), old);
    tester.click("run-convert");
    tester.wait_for_scan();
    let status = tester.label("convert-status");
    assert_eq!(status, "Converted 1 album. The old files are in the trash.");
    let trashed = setup.folders.data().join("Trash/files/1.flac");
    assert_eq!(fs::read(trashed).unwrap(), old);
    tester.click("close-convert");
    assert_eq!(tester.label("queue-position"), "1 of 1");

    // A plan that's still open doesn't get in the way of an edit, but an edit has to be
    // finished first.
    tester.click("convert-album");
    tester.wait_for_scan();
    assert!(tester.has("run-convert"));
    tester.go_to("Lyrics");
    tester.click("edit-album");
    tester.wait_for_scan();
    assert_eq!(tester.label("edit-status"), "Nothing changes");
    tester.go_to("Format");
    tester.click("convert-album");
    assert_eq!(tester.label("edit-error"), "Write or cancel this first");
}

/// The same albums, but with sound, because changing a song checks that.
fn scanned_with_sound() -> Setup {
    let setup = setup();
    let music = setup.folder.path().join("music");
    for (file, artist, title) in [
        ("Homogenic/1.flac", "Björk", "Hunter"),
        ("Homogenic/2.flac", "Björk", "Jóga"),
        ("Dummy/1.flac", "Portishead", "Roads"),
    ] {
        let album = file.split('/').next().unwrap();
        let samples = [100, -100].repeat(44_100);
        let song = Flac::default().comments(tags(artist, album, title));
        write(&music.join(file), &song.sound(&samples).build());
    }
    setup.engine.scan(Options::default()).finish().unwrap();
    setup
}

/// The value of a tag of the song in this file.
fn tag_of(setup: &Setup, file: &str, name: &str) -> Option<String> {
    setup.engine.scan(Options::default()).finish().unwrap();
    let library = setup.engine.library().unwrap();
    let mut tracks = library.tracks().iter();
    let track = tracks.find(|track| track.track.path == Path::new(file));
    let tags = &track.unwrap().track.tags;
    tags.named(name).next().map(str::to_owned)
}

#[gpui_kit::test]
fn writes_a_release_and_undoes_it(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = open_unmatched(&setup, cx);
    let file = setup.folder.path().join("music/Homogenic/1.flac");
    let before = fs::read(&file).unwrap();
    tester.click("fix-album");
    tester.wait_for_scan();
    assert_eq!(
        tester.label("edit-verdict"),
        "Check this: 2 editions fit equally well"
    );
    assert!(
        tester
            .label("edit-status")
            .starts_with("New tags for 2 songs.")
    );

    // The other edition.
    tester.click("show-releases");
    tester.with(|window, cx| window.click(("edition", 1_usize), cx));
    tester.wait_for_scan();
    assert_eq!(tester.label("edit-verdict"), "Chosen by you");
    assert!(tester.label("edit-release").starts_with("1997-09-22, JP"));
    assert_eq!(fs::read(&file).unwrap(), before);

    tester.click("write-edit");
    tester.wait_for_scan();
    assert_eq!(tester.label("message"), "Changed Homogenic");
    assert!(!tester.has("edit-page"));
    let id = || tag_of(&setup, "Homogenic/1.flac", "MUSICBRAINZ_ALBUMID");
    assert_eq!(id().as_deref(), Some(SECOND));

    tester.click("undo");
    tester.wait_for_scan();
    assert_eq!(tester.label("message"), "Undid the changes to Homogenic");
    assert!(!tester.has("undo"));
    assert_eq!(id(), None);
}

#[gpui_kit::test]
fn goes_from_the_release_to_its_tags(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = open_unmatched(&setup, cx);
    tester.click("change-release");
    tester.wait_for_scan();
    tester.with(|window, cx| window.click(("edition", 1_usize), cx));
    tester.click("write-release");
    tester.wait_for_scan();
    assert_eq!(tester.label("edit-verdict"), "Chosen by you");
    assert!(tester.label("edit-release").starts_with("1997-09-22, JP"));

    // Looking at something else doesn't lose it.
    tester.go_to("Albums");
    assert!(!tester.has("edit-page"));
    tester.click("edit");
    assert!(tester.has("edit-page"));
    tester.click("cancel-edit");
    assert!(!tester.has("edit-page"));
    assert!(!tester.has("edit"));
    let id = tag_of(&setup, "Homogenic/1.flac", "MUSICBRAINZ_ALBUMID");
    assert_eq!(id, None);
}

#[gpui_kit::test]
fn edits_by_hand(cx: &mut TestAppContext) {
    let setup = scanned_with_sound();
    let mut tester = Tester::open_with_height(&setup, 1600., cx);
    tester.go_to("Lyrics");
    tester.click("edit-album");
    tester.wait_for_scan();
    assert_eq!(tester.label("edit-status"), "Nothing changes");

    tester.click("edit-ALBUM");
    tester.with(|window, cx| {
        window.press("ctrl-a", cx);
        window.input("Dummy (Deluxe)", cx);
    });
    tester.click("finish-typing");
    assert_eq!(tester.label("value-ALBUM"), "Dummy (Deluxe)");
    assert_eq!(tester.label("tag-ALBUM-all"), "Dummy (Deluxe)");

    // A name that no file can store.
    tester.click("new-tag");
    tester.with(|window, cx| window.input("Trip-Hop\nDowntempo", cx));
    tester.click("tag-name");
    tester.with(|window, cx| window.input("a=b", cx));
    tester.click("finish-typing");
    assert!(tester.label("edit-error").starts_with("A tag can't have"));
    tester.with(|window, cx| {
        window.press("ctrl-a", cx);
        window.input("mood", cx);
    });
    tester.click("finish-typing");
    assert_eq!(tester.label("value-MOOD"), "Trip-Hop; Downtempo");

    tester.click("remove-ARTIST");
    assert_eq!(tester.label("tag-ARTIST-all"), "Removed");
    tester.click("keep-ARTIST-all");
    assert_eq!(tester.label("value-ARTIST"), "Portishead");

    tester.click("edit-lyrics-0");
    tester.with(|window, cx| window.input("[00:01.00]Oh, can't anybody see", cx));
    tester.click("finish-typing");
    assert_eq!(tester.label("song-lyrics-0"), "New, with timestamps");

    let picture = setup.folder.path().join("picture.png");
    RgbImage::from_pixel(4, 4, Rgb([200, 0, 0]))
        .save(&picture)
        .unwrap();
    tester.click("cover-file");
    let path = picture.to_string_lossy().into_owned();
    tester.with(|window, cx| {
        window.input(&path, cx);
        window.press("enter", cx);
    });
    assert_eq!(tester.label("edit-cover"), "New cover from picture.png");
    let status = "New tags for 1 song, 2 new files. The sound stays the same.";
    assert_eq!(tester.label("edit-status"), status);
    let folder = setup.folder.path().join("music/Dummy");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);

    tester.click("write-edit");
    tester.wait_for_scan();
    assert_eq!(tester.label("message"), "Changed Dummy");
    // It has what it needs now.
    assert!(tester.has("nothing-to-fix"));
    let lyrics = fs::read_to_string(folder.join("1.lrc")).unwrap();
    assert_eq!(lyrics, "[00:01.00]Oh, can't anybody see");
    assert_eq!(
        fs::read(folder.join("cover.png")).unwrap(),
        fs::read(&picture).unwrap()
    );
    let tag = |name| tag_of(&setup, "Dummy/1.flac", name);
    assert_eq!(tag("ALBUM").as_deref(), Some("Dummy (Deluxe)"));
    assert_eq!(tag("MOOD").as_deref(), Some("Trip-Hop"));
}

#[gpui_kit::test]
fn edits_one_song(cx: &mut TestAppContext) {
    let setup = scanned_with_sound();
    let mut tester = Tester::open(&setup, cx);
    tester.go_to("Tracks");
    tester.select_row(1);
    tester.click("edit-tags");
    tester.wait_for_scan();
    assert_eq!(tester.label("value-TITLE"), "Jóga");
    tester.click("remove-ARTIST");
    assert_eq!(tester.label("tag-ARTIST-1"), "Removed");
    tester.click("write-edit");
    tester.wait_for_scan();
    assert_eq!(tag_of(&setup, "Homogenic/2.flac", "ARTIST"), None);
    let other = tag_of(&setup, "Homogenic/1.flac", "ARTIST");
    assert_eq!(other.as_deref(), Some("Björk"));
}
