//! Scans fake libraries, especially ones where something goes wrong.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use proptest::prelude::*;
use recension_engine::files::{Files, Item, ItemKind};
use recension_engine::scan::{Error, Event, Options, Summary, scan};
use recension_index::{Everything, Index, Stamp};
use recension_testkit::flac::Flac;

/// Files in memory. Folders exist if there's something in them.
#[derive(Clone, Default)]
struct Fake {
    files: BTreeMap<PathBuf, (Stamp, Vec<u8>)>,
    links: Vec<PathBuf>,
    unreadable: Vec<PathBuf>,
    is_missing: bool,
    clock: i64,
    opened: RefCell<Vec<PathBuf>>,
}

impl Fake {
    fn new(files: &[(&str, &str)]) -> Self {
        let mut fake = Self::default();
        for (path, title) in files {
            fake.write(path, title);
        }
        fake
    }

    /// Writes a FLAC file with this title.
    fn write(&mut self, path: &str, title: &str) {
        self.clock += 1;
        let content = Flac::default().comments([format!("TITLE={title}")]).build();
        let stamp = Stamp {
            size: content.len() as u64,
            modified: self.clock,
            changed: self.clock,
        };
        self.files.insert(path.into(), (stamp, content));
    }

    fn remove(&mut self, path: &str) {
        self.files.remove(Path::new(path)).unwrap();
    }

    fn set_modified(&mut self, path: &str, modified: i64) {
        self.files.get_mut(Path::new(path)).unwrap().0.modified = modified;
    }

    /// The files opened since the last call.
    fn opened(&self) -> Vec<PathBuf> {
        self.opened.take()
    }
}

impl Files for &Fake {
    type File = Cursor<Vec<u8>>;

    fn list(&self, folder: &Path) -> io::Result<Vec<Item>> {
        if self.is_missing {
            return Err(io::ErrorKind::NotFound.into());
        }
        if self.unreadable.iter().any(|path| path == folder) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut items = BTreeMap::new();
        let links = self.links.iter().map(|path| (path, ItemKind::LinkedFolder));
        let files = self
            .files
            .iter()
            .map(|(path, (stamp, _))| (path, ItemKind::File(*stamp)));
        for (path, kind) in files.chain(links) {
            let Ok(rest) = path.strip_prefix(folder) else {
                continue;
            };
            let name = rest.iter().next().unwrap().to_owned();
            let is_here = rest.iter().count() == 1;
            items.insert(name, if is_here { kind } else { ItemKind::Folder });
        }
        // Real folders aren't sorted either.
        let items = items.into_iter().rev();
        Ok(items.map(|(name, kind)| Item { name, kind }).collect())
    }

    fn open(&self, file: &Path) -> io::Result<Self::File> {
        self.opened.borrow_mut().push(file.to_owned());
        if self.unreadable.iter().any(|path| path == file) {
            return Err(io::Error::other("the disk is having a bad day"));
        }
        Ok(Cursor::new(self.files[file].1.clone()))
    }
}

fn try_scan(files: &Fake, index: &mut Index) -> Result<Summary, Error> {
    let cancel = AtomicBool::new(false);
    scan(&files, index, Options::default(), |_| {}, &cancel)
}

fn scan_all(files: &Fake, index: &mut Index) -> Summary {
    try_scan(files, index).unwrap()
}

/// An index of `files`.
fn indexed(files: &Fake) -> Index {
    let mut index = Index::in_memory().unwrap();
    scan_all(files, &mut index);
    files.opened();
    index
}

/// Everything in the index, in an order that doesn't depend on its history.
fn content(index: &mut Index) -> Everything {
    let mut everything = index.load().unwrap();
    everything.tracks.sort_by(|a, b| a.path.cmp(&b.path));
    everything.unreadable.sort_by(|a, b| a.path.cmp(&b.path));
    everything.other_files.sort();
    everything
}

fn paths(paths: &[&str]) -> Vec<PathBuf> {
    paths.iter().map(PathBuf::from).collect()
}

const SMALL: &[(&str, &str)] = &[
    ("A/1.flac", "one"),
    ("A/2.flac", "two"),
    ("B/1.flac", "three"),
];

mod changes {
    use super::*;

    #[test]
    fn reads_new_files_folder_by_folder() {
        let mut files = Fake::new(SMALL);
        files.write("A/a/1.flac", "deeper");
        files.write("A/cover.jpg", "not read");
        files.write("top.flac", "");
        let mut index = Index::in_memory().unwrap();
        let summary = scan_all(&files, &mut index);
        assert_eq!((summary.files, summary.added), (6, 6));
        let expected = ["top.flac", "A/1.flac", "A/2.flac", "A/a/1.flac", "B/1.flac"];
        assert_eq!(files.opened(), paths(&expected));
        assert_eq!(content(&mut index).other_files, paths(&["A/cover.jpg"]));
    }

    #[test]
    fn reads_nothing_if_nothing_changed() {
        let files = Fake::new(SMALL);
        let mut index = indexed(&files);
        let summary = scan_all(&files, &mut index);
        assert_eq!(
            summary,
            Summary {
                files: 3,
                ..Summary::default()
            }
        );
        assert!(files.opened().is_empty());
    }

    #[test]
    fn a_full_scan_reads_everything() {
        let files = Fake::new(SMALL);
        let mut index = indexed(&files);
        let cancel = AtomicBool::new(false);
        let summary = scan(&&files, &mut index, Options { full: true }, |_| {}, &cancel).unwrap();
        assert_eq!((summary.added, summary.updated), (0, 3));
        assert_eq!(files.opened().len(), 3);
    }

    /// `tb sync-music` misses this.
    #[test]
    fn notices_an_edit_that_keeps_the_size() {
        let mut files = Fake::new(SMALL);
        let mut index = indexed(&files);
        files.write("A/1.flac", "ONE");
        assert_eq!(scan_all(&files, &mut index).updated, 1);
        assert_eq!(files.opened(), paths(&["A/1.flac"]));
        assert_eq!(content(&mut index), content(&mut indexed(&files)));
    }

    /// `tb sync-music` misses this too.
    #[test]
    fn notices_a_replacement_with_an_older_time() {
        let mut files = Fake::new(SMALL);
        let mut index = indexed(&files);
        files.set_modified("A/1.flac", -5);
        assert_eq!(scan_all(&files, &mut index).updated, 1);
    }

    /// Some taggers put the old time back after an edit.
    #[test]
    fn notices_an_edit_that_hides_itself() {
        let mut files = Fake::new(SMALL);
        let mut index = indexed(&files);
        let before = files.files[Path::new("A/1.flac")].0.modified;
        files.write("A/1.flac", "ONE");
        files.set_modified("A/1.flac", before);
        assert_eq!(scan_all(&files, &mut index).updated, 1);
        assert_eq!(content(&mut index), content(&mut indexed(&files)));
    }

    #[test]
    fn forgets_deleted_files() {
        let mut files = Fake::new(SMALL);
        let mut index = indexed(&files);
        files.remove("A/1.flac");
        assert_eq!(scan_all(&files, &mut index).removed, 1);
        assert_eq!(content(&mut index), content(&mut indexed(&files)));
    }
}

mod trouble {
    use super::*;

    #[test]
    fn a_missing_library_changes_nothing() {
        let mut files = Fake::new(SMALL);
        let mut index = indexed(&files);
        let before = content(&mut index);
        files.is_missing = true;
        assert!(matches!(
            try_scan(&files, &mut index),
            Err(Error::NoLibrary(_))
        ));
        assert_eq!(content(&mut index), before);
    }

    /// What an unmounted disk looks like.
    #[test]
    fn a_library_that_became_empty_changes_nothing() {
        let mut index = indexed(&Fake::new(SMALL));
        let before = content(&mut index);
        assert!(matches!(
            try_scan(&Fake::default(), &mut index),
            Err(Error::Empty)
        ));
        assert_eq!(content(&mut index), before);
    }

    #[test]
    fn a_library_may_be_empty_from_the_start() {
        let mut index = Index::in_memory().unwrap();
        assert_eq!(scan_all(&Fake::default(), &mut index), Summary::default());
    }

    #[test]
    fn an_unreadable_folder_keeps_its_files() {
        let mut files = Fake::new(SMALL);
        files.write("A/a/1.flac", "deeper");
        files.write("AB/1.flac", "similar name");
        let mut index = indexed(&files);
        files.remove("AB/1.flac");
        files.unreadable = paths(&["A"]);
        let summary = scan_all(&files, &mut index);
        assert_eq!(summary.unreadable_folders.len(), 1);
        assert_eq!(summary.unreadable_folders[0].0, Path::new("A"));
        assert_eq!(summary.removed, 1);
        assert_eq!(content(&mut index).tracks.len(), 4);
    }

    #[test]
    fn if_no_folder_is_readable_everything_stays() {
        let mut files = Fake::new(SMALL);
        let mut index = indexed(&files);
        files.unreadable = paths(&["A", "B"]);
        assert_eq!(scan_all(&files, &mut index).removed, 0);
        assert_eq!(content(&mut index).tracks.len(), 3);
    }

    #[test]
    fn a_damaged_file_is_remembered_as_such() {
        let mut files = Fake::new(SMALL);
        files
            .files
            .get_mut(Path::new("A/1.flac"))
            .unwrap()
            .1
            .truncate(20);
        let mut index = indexed(&files);
        let everything = content(&mut index);
        assert_eq!(everything.tracks.len(), 2);
        assert_eq!(
            everything.unreadable[0].error,
            "damaged FLAC file: the file is cut off"
        );
        // Reading it again won't help.
        scan_all(&files, &mut index);
        assert!(files.opened().is_empty());
    }

    #[test]
    fn a_disk_error_is_tried_again() {
        let mut files = Fake::new(SMALL);
        files.unreadable = paths(&["A/1.flac"]);
        let mut index = indexed(&files);
        assert_eq!(content(&mut index).unreadable.len(), 1);
        files.unreadable.clear();
        scan_all(&files, &mut index);
        assert_eq!(files.opened(), paths(&["A/1.flac"]));
        assert_eq!(content(&mut index).tracks.len(), 3);
    }

    #[test]
    fn linked_folders_are_reported_but_not_followed() {
        let mut files = Fake::new(SMALL);
        files.links = paths(&["B/link"]);
        let summary = scan_all(&files, &mut Index::in_memory().unwrap());
        assert_eq!(summary.linked_folders, paths(&["B/link"]));
        assert_eq!(summary.files, 3);
    }
}

/// Scans, but cancels at the given event. Returns whether that happened.
fn interrupted_scan(files: &Fake, index: &mut Index, at: usize) -> bool {
    let cancel = AtomicBool::new(false);
    let events = Cell::new(0);
    let report = |_: Event| {
        if events.replace(events.get() + 1) == at {
            cancel.store(true, Ordering::Relaxed);
        }
    };
    scan(&files, index, Options::default(), report, &cancel).unwrap();
    events.get() > at
}

/// Stops a scan at every possible point. Nothing may be forgotten by the
/// interrupted scan, and the next one has to finish the job.
#[test]
fn an_interrupted_scan_can_be_finished_later() {
    let before = Fake::new(SMALL);
    let mut after = before.clone();
    after.remove("A/2.flac");
    after.write("A/1.flac", "changed");
    // Enough for more than one batch.
    for number in 0..600 {
        after.write(&format!("C/{number}.txt"), "");
    }
    after.write("D/1.flac", "last");
    let expected = content(&mut indexed(&after));

    // Every event at the start and the end, and some in between.
    let mut at = 0;
    loop {
        let mut index = indexed(&before);
        let was_interrupted = interrupted_scan(&after, &mut index, at);
        let halfway = content(&mut index);
        if was_interrupted && at < 600 {
            let kept = halfway
                .tracks
                .iter()
                .any(|t| t.path == Path::new("A/2.flac"));
            assert!(kept, "forgot a file after event {at}");
        }
        scan_all(&after, &mut index);
        assert!(content(&mut index) == expected, "wrong after event {at}");
        if !was_interrupted {
            break;
        }
        at += if (10..495).contains(&at) { 97 } else { 1 };
    }
    assert!(at > 600);
}

#[derive(Clone, Debug)]
enum Change {
    Write(&'static str, &'static str),
    Remove(&'static str),
    Scan,
    Interrupt(usize),
}

fn any_change() -> impl Strategy<Value = Change> {
    let path = || {
        prop::sample::select(vec![
            "1.flac",
            "A/1.flac",
            "A/2.txt",
            "A/b/1.flac",
            "B/1.flac",
        ])
    };
    prop_oneof![
        3 => (path(), prop::sample::select(vec!["x", "y", "long"])).prop_map(|(p, t)| Change::Write(p, t)),
        2 => path().prop_map(Change::Remove),
        1 => Just(Change::Scan),
        1 => (0..8_usize).prop_map(Change::Interrupt),
    ]
}

proptest! {
    /// Whatever happened before, a scan ends with what a new index would have.
    #[test]
    fn history_does_not_matter(changes in prop::collection::vec(any_change(), 0..20)) {
        let mut files = Fake::default();
        // So that it's never empty.
        files.write("always.flac", "here");
        let mut index = Index::in_memory().unwrap();
        for change in changes {
            match change {
                Change::Write(path, title) => files.write(path, title),
                Change::Remove(path) => drop(files.files.remove(Path::new(path))),
                Change::Scan => drop(scan_all(&files, &mut index)),
                Change::Interrupt(at) => drop(interrupted_scan(&files, &mut index, at)),
            }
        }
        scan_all(&files, &mut index);
        prop_assert_eq!(content(&mut index), content(&mut indexed(&files)));
    }
}
