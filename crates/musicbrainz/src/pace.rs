//! Keeps the pace that MusicBrainz asks for.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{Clock, Error, is_cancelled};

/// A bit more than the second that MusicBrainz wants, because requests don't
/// all take equally long to get there.
const BETWEEN: Duration = Duration::from_millis(1100);

/// Makes sure that there is only one request at a time, and at most one per
/// second. This also holds between the window and the command line, because
/// both use the same file.
#[derive(Clone, Debug)]
pub struct Pace {
    file: PathBuf,
}

impl Pace {
    /// Uses `file` to keep the time of the last request. It's created if
    /// needed, with its folder.
    #[must_use]
    pub const fn new(file: PathBuf) -> Self {
        Self { file }
    }

    /// Calls `request` when it's time.
    pub(crate) fn next<T>(
        &self,
        clock: &impl Clock,
        cancel: &AtomicBool,
        request: impl FnOnce() -> T,
    ) -> Result<T, Error> {
        is_cancelled(cancel)?;
        let mut file = self.open().map_err(Error::Pace)?;
        // Someone else may hold this for as long as their request takes.
        while let Err(error) = file.try_lock() {
            match error {
                fs::TryLockError::WouldBlock => sleep(clock, cancel, Duration::from_millis(100))?,
                fs::TryLockError::Error(error) => return Err(Error::Pace(error)),
            }
        }
        let last = read(&mut file).map_err(Error::Pace)?;
        // If the clock was set back, the last request seems to be in the future.
        let since = clock.now().duration_since(last).unwrap_or_default();
        sleep(clock, cancel, BETWEEN.saturating_sub(since))?;
        write(&mut file, clock.now()).map_err(Error::Pace)?;
        // Closing the file unlocks it.
        Ok(request())
    }

    fn open(&self) -> io::Result<File> {
        if let Some(folder) = self.file.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        options.open(&self.file)
    }
}

/// Waits, but not after someone asked to stop.
pub(crate) fn sleep(
    clock: &impl Clock,
    cancel: &AtomicBool,
    mut time: Duration,
) -> Result<(), Error> {
    while !time.is_zero() {
        is_cancelled(cancel)?;
        let step = time.min(Duration::from_millis(100));
        clock.sleep(step);
        time -= step;
    }
    is_cancelled(cancel)
}

fn read(file: &mut File) -> io::Result<SystemTime> {
    let mut text = Vec::new();
    file.read_to_end(&mut text)?;
    // Anything else in there means that we don't know, which is no problem.
    let millis = str::from_utf8(&text)
        .ok()
        .and_then(|text| text.parse().ok());
    let time = UNIX_EPOCH.checked_add(Duration::from_millis(millis.unwrap_or(0)));
    Ok(time.unwrap_or(UNIX_EPOCH))
}

fn write(file: &mut File, time: SystemTime) -> io::Result<()> {
    let millis = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    file.set_len(0)?;
    file.rewind()?;
    write!(file, "{millis}")
}
