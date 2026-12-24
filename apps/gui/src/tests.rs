//! Clicks around in the real window, without showing it.

use std::fs;
use std::path::Path;
use std::thread;
use std::time::Duration;

use gpui_kit::base::Root;
use gpui_kit::component::table::TableState;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, AppContext, Context, Entity, TestAppContext, Window, WindowHandle, px, size};
use recension_engine::Engine;
use recension_engine::config::{Config, FirstPage, Theme};
use recension_engine::scan::Options;
use recension_testkit::flac::Flac;
use tempfile::TempDir;

use crate::details::Selected;
use crate::main_window::MainWindow;
use crate::rows::Rows;

struct Setup {
    folder: TempDir,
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
    let config = Config {
        library: music,
        index: folder.path().join("index.db"),
        covers: folder.path().join("covers"),
        first_page: FirstPage::default(),
        theme: Theme::default(),
        lossy_copy: None,
        lossy_bitrate: 96,
    };
    Setup {
        engine: Engine::new(config).unwrap(),
        folder,
    }
}

fn song(artist: &str, album: &str, title: &str) -> Vec<u8> {
    let tags = [
        format!("ARTIST={artist}"),
        format!("ALBUM={album}"),
        format!("TITLE={title}"),
        "TRACKNUMBER=1".to_owned(),
        "MUSICBRAINZ_TRACKID=recording".to_owned(),
        format!("MUSICBRAINZ_ALBUMID={album}"),
    ];
    Flac::default().comments(tags).build()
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
    fn open(engine: &Engine, cx: &'a mut TestAppContext) -> Self {
        cx.update(crate::init);
        let mut view = None;
        let window = cx.open_window(
            size(px(1280.), px(800.)),
            |window: &mut Window, cx: &mut Context<Root>| {
                let main = cx.new(|cx| MainWindow::new(engine.clone(), window, cx));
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

const HOMOGENIC: &str = "Björk, Homogenic, 2";
const DUMMY: &str = "Portishead, Dummy, 1, no cover, no lyrics";

#[gpui_kit::test]
fn lists_albums_tracks_and_unreadable_files(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup.engine, cx);
    assert_eq!(tester.rows(), [HOMOGENIC, DUMMY]);
    assert_eq!(tester.label("shown"), "2 albums");

    tester.click("tracks");
    assert_eq!(tester.rows().len(), 3);
    assert_eq!(tester.rows()[0], "Björk, Homogenic, Hunter, 0:01");

    // Clicking it again changes nothing.
    tester.click("tracks");
    assert_eq!(tester.label("shown"), "3 tracks");

    tester.click("unreadable");
    assert_eq!(tester.rows(), ["broken.flac, not a supported audio file"]);
    tester.click("albums");
    assert_eq!(tester.rows(), [HOMOGENIC, DUMMY]);
}

#[gpui_kit::test]
fn combines_search_and_problems(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup.engine, cx);
    tester.click("lyrics");
    assert_eq!(tester.rows(), [DUMMY]);

    // The search box has the focus from the start.
    tester.with(|window, cx| {
        window.press("ctrl-f", cx);
        window.input("bjork", cx);
    });
    assert_eq!(tester.rows(), [""; 0]);
    tester.click("lyrics");
    assert_eq!(tester.rows(), [HOMOGENIC]);
}

#[gpui_kit::test]
fn shows_details(cx: &mut TestAppContext) {
    let setup = scanned();
    let mut tester = Tester::open(&setup.engine, cx);
    tester.select_row(0);
    assert_eq!(tester.selected(), Some(Selected::Album(0)));
    tester.with(|window, cx| window.click(("album-track", 1_usize), cx));
    assert_eq!(tester.selected(), Some(Selected::Track(1)));
    tester.click("show-album");
    assert_eq!(tester.selected(), Some(Selected::Album(0)));

    tester.click("unreadable");
    tester.select_row(0);
    assert_eq!(tester.selected(), Some(Selected::Unreadable(0)));
}

#[gpui_kit::test]
fn scans_an_empty_index(cx: &mut TestAppContext) {
    let setup = setup();
    let mut tester = Tester::open(&setup.engine, cx);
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
    let mut tester = Tester::open(&setup.engine, cx);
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
    let mut tester = Tester::open(&setup.engine, cx);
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
