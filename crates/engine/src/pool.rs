//! Lets several threads work on what one thread reads and writes.
//!
//! Music may be on an HDD, which is slow if more than one thread uses it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread;

/// How many bytes to keep in memory for the threads. There can be one more song.
pub(crate) const MEMORY: usize = 1 << 30;

/// What came out of a job.
pub(crate) enum Outcome<T> {
    /// It worked.
    Done(T),
    /// It didn't, and why.
    Failed(String),
    /// Nobody tried.
    Cancelled,
}

/// Calls `drive` on this thread, while others do the jobs that it sends. There's one
/// outcome for each job, with the same number, but in any order.
pub(crate) fn run<J: Send, T: Send, R>(
    threads: usize,
    cancel: &AtomicBool,
    work: impl Fn(J) -> Result<T, String> + Sync,
    drive: impl FnOnce(&Sender<(usize, J)>, &Receiver<(usize, Outcome<T>)>) -> R,
) -> R {
    let (job_sender, jobs) = mpsc::channel();
    let (jobs, work) = (&Mutex::new(jobs), &work);
    thread::scope(|scope| {
        // The threads end once these are gone, even if this one panics.
        let (job_sender, (outcome_sender, outcomes)) = (job_sender, mpsc::channel());
        for _ in 0..threads.max(1) {
            let outcome_sender = outcome_sender.clone();
            scope.spawn(move || {
                loop {
                    let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok((number, job)) = job else {
                        return;
                    };
                    let outcome = if cancel.load(Ordering::Relaxed) {
                        Outcome::Cancelled
                    } else {
                        attempt(|| work(job))
                    };
                    if outcome_sender.send((number, outcome)).is_err() {
                        return;
                    }
                }
            });
        }
        drive(&job_sender, &outcomes)
    })
}

/// One strange file shouldn't stop everything. The codecs have no state that could be
/// left half finished.
fn attempt<T>(work: impl FnOnce() -> Result<T, String>) -> Outcome<T> {
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(Ok(result)) => Outcome::Done(result),
        Ok(Err(error)) => Outcome::Failed(error),
        Err(_) => Outcome::Failed("the codec crashed".into()),
    }
}
