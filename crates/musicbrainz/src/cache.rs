//! Keeps answers, so that nobody has to ask twice.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Result};

/// The answers so far. Deleting it only costs time.
#[derive(Debug)]
pub struct Cache {
    db: Connection,
}

impl Cache {
    /// Opens the file at `path`, or creates it. Its folder has to exist.
    ///
    /// # Errors
    ///
    /// If the file can't be used.
    pub fn open(path: &Path) -> Result<Self> {
        Self::prepare(Connection::open(path)?)
    }

    /// Answers that disappear when it's closed.
    ///
    /// # Errors
    ///
    /// If SQLite fails.
    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(db: Connection) -> Result<Self> {
        // The CLI and the GUI may both be running.
        db.busy_timeout(Duration::from_secs(10))?;
        db.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        db.execute(
            "CREATE TABLE IF NOT EXISTS answer (
                question TEXT PRIMARY KEY,
                -- In seconds since 1970.
                time     INTEGER NOT NULL,
                answer   BLOB NOT NULL
            ) STRICT",
            [],
        )?;
        db.execute(
            "DELETE FROM answer WHERE time < unixepoch() - ?",
            [crate::KEEP_RELEASES.as_secs()],
        )?;
        Ok(Self { db })
    }

    /// The answer, if it isn't older than `keep`.
    pub(crate) fn get(
        &self,
        question: &str,
        now: SystemTime,
        keep: Duration,
    ) -> Result<Option<Vec<u8>>> {
        let oldest = seconds(now).saturating_sub(keep.as_secs());
        let mut query = self
            .db
            .prepare_cached("SELECT answer FROM answer WHERE question = ? AND time >= ?")?;
        query
            .query_row((question, oldest), |row| row.get(0))
            .optional()
    }

    pub(crate) fn put(&self, question: &str, now: SystemTime, answer: &[u8]) -> Result<()> {
        let mut query = self
            .db
            .prepare_cached("INSERT OR REPLACE INTO answer VALUES (?, ?, ?)")?;
        query.execute((question, seconds(now), answer))?;
        Ok(())
    }
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_answers_expire() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("answers");
        let now = SystemTime::now();
        let hour = Duration::from_secs(60 * 60);
        let cache = Cache::open(&path).unwrap();
        cache.put("a", now, b"1").unwrap();
        cache.put("old", now - 24 * 31 * hour, b"2").unwrap();
        let get = |question, now| cache.get(question, now, hour).unwrap();
        assert_eq!(get("a", now + hour / 2).as_deref(), Some(&b"1"[..]));
        assert_eq!(get("a", now + 2 * hour), None);
        assert_eq!(get("b", now), None);

        // The next time, the oldest ones are deleted.
        let rows = |cache: &Cache| -> u32 {
            let count = "SELECT count(*) FROM answer";
            cache.db.query_row(count, [], |row| row.get(0)).unwrap()
        };
        assert_eq!(rows(&cache), 2);
        assert_eq!(rows(&Cache::open(&path).unwrap()), 1);
    }
}
