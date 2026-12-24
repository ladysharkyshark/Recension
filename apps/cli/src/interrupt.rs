//! Ctrl+C.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use signal_hook::consts::SIGINT;
use signal_hook::flag;

/// The exit code that shells use for Ctrl+C.
const EXIT_CODE: i32 = 130;

/// Lets a scan or a sync end properly on Ctrl+C. Otherwise, and the second time, Ctrl+C
/// quits right away as usual.
pub struct Interrupt {
    quits: Arc<AtomicBool>,
}

impl Interrupt {
    pub fn new() -> io::Result<Self> {
        let quits = Arc::new(AtomicBool::new(true));
        // These run in this order.
        flag::register_conditional_shutdown(SIGINT, EXIT_CODE, Arc::clone(&quits))?;
        flag::register(SIGINT, Arc::clone(&quits))?;
        Ok(Self { quits })
    }

    /// From now on, the next Ctrl+C only makes [`Catch::is_caught`] true.
    pub fn catch(&self) -> Catch<'_> {
        self.quits.store(false, Ordering::SeqCst);
        Catch(self)
    }
}

/// Catches one Ctrl+C for as long as it lives.
pub struct Catch<'a>(&'a Interrupt);

impl Catch<'_> {
    pub fn is_caught(&self) -> bool {
        self.0.quits.load(Ordering::SeqCst)
    }
}

impl Drop for Catch<'_> {
    fn drop(&mut self) {
        self.0.quits.store(true, Ordering::SeqCst);
    }
}
