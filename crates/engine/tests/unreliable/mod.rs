//! A folder where things go wrong.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind, panic_any};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Once;

use recension_engine::target::{Content, Folder, Target, Trashed};
use recension_index::Stamp;

pub type Files = BTreeMap<PathBuf, Vec<u8>>;

/// How something gets interrupted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interruption {
    Before,
    /// After half of a file was written, or after any other step.
    After,
    /// It goes on, but this step fails.
    #[allow(dead_code, reason = "not all tests use it")]
    Error,
}

/// The payload of the panic that stands for a crash or a power cut.
struct Crash;

/// Decides when things go wrong. Several folders can share it.
#[derive(Default)]
pub struct Steps {
    /// How many steps go well, and what happens then.
    pub interruption: Cell<Option<(usize, Interruption)>>,
    /// This always fails.
    pub broken: Cell<Option<&'static str>>,
    /// What another program does right before a file gets a second name.
    pub before_link: Cell<Option<Box<dyn FnOnce()>>>,
}

pub struct Unreliable {
    pub folder: Folder,
    pub steps: Rc<Steps>,
}

/// Calls `work`, and returns `None` if a [`Crash`] stops it.
pub fn interrupt<R>(work: impl FnOnce() -> R) -> Option<R> {
    // Don't print hundreds of panics.
    static QUIET: Once = Once::new();
    QUIET.call_once(|| {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !info.payload().is::<Crash>() {
                print(info);
            }
        }));
    });
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(result) => Some(result),
        Err(panic) if panic.is::<Crash>() => None,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

impl Unreliable {
    fn step<R>(
        &self,
        name: &str,
        half: impl FnOnce(),
        step: impl FnOnce() -> io::Result<R>,
    ) -> io::Result<R> {
        if self.steps.broken.get() == Some(name) {
            return Err(io::Error::other("broken"));
        }
        match self.steps.interruption.get() {
            Some((0, Interruption::Before)) => panic_any(Crash),
            Some((0, Interruption::After)) => {
                half();
                panic_any(Crash)
            }
            Some((0, Interruption::Error)) => {
                self.steps.interruption.set(None);
                Err(io::Error::other("this step fails"))
            }
            Some((left, how)) => {
                self.steps.interruption.set(Some((left - 1, how)));
                step()
            }
            None => step(),
        }
    }

    /// For steps that either happen or don't.
    fn whole<R>(&self, name: &str, step: impl Fn() -> io::Result<R>) -> io::Result<R> {
        self.step(name, || drop(step()), &step)
    }
}

impl Target for Unreliable {
    fn stamp(&self, file: &Path) -> io::Result<Option<Stamp>> {
        self.folder.stamp(file)
    }

    fn open(&self, file: &Path) -> io::Result<File> {
        self.folder.open(file)
    }

    fn create(&self, file: &Path, content: &mut Content<'_>) -> io::Result<Stamp> {
        let half = || drop(self.folder.create(file, &mut Content::Bytes(b"hal")));
        self.step("create", half, || self.folder.create(file, content))
    }

    fn is_same(&self, file: &Path, content: &mut dyn Read) -> io::Result<bool> {
        self.folder.is_same(file, content)
    }

    fn rename(&self, from: &Path, to: &Path, replace: bool) -> io::Result<()> {
        self.whole("rename", || self.folder.rename(from, to, replace))
    }

    fn link(&self, from: &Path, to: &Path) -> io::Result<()> {
        if let Some(act) = self.steps.before_link.take() {
            act();
        }
        self.whole("link", || self.folder.link(from, to))
    }

    fn copy_permissions(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.whole("copy_permissions", || {
            self.folder.copy_permissions(from, to)
        })
    }

    fn restore(&self, file: &Trashed) -> io::Result<()> {
        self.whole("restore", || self.folder.restore(file))
    }

    fn trash(&self, file: &Path) -> io::Result<Trashed> {
        self.whole("trash", || self.folder.trash(file))
    }

    fn delete(&self, file: &Path) -> io::Result<()> {
        self.whole("delete", || self.folder.delete(file))
    }

    fn delete_folder(&self, folder: &Path) -> io::Result<()> {
        self.whole("delete_folder", || self.folder.delete_folder(folder))
    }

    fn sync(&self, folder: &Path) -> io::Result<()> {
        self.whole("sync", || self.folder.sync(folder))
    }

    fn clean_up(&self) -> io::Result<()> {
        self.whole("clean_up", || self.folder.clean_up())
    }
}

pub fn files_in(folder: &Path) -> Files {
    let mut files = Files::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(current) = folders.pop() {
        for entry in fs::read_dir(current).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let name = path.strip_prefix(folder).unwrap().to_owned();
                files.insert(name, fs::read(path).unwrap());
            }
        }
    }
    files
}
