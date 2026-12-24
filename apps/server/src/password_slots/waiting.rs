//! For tests with something to do while a request waits for a slot: seeing that it does, and
//! having it wait until they're done. The server's limit for a whole request still holds.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

static ASKED: AtomicUsize = AtomicUsize::new(0);
static PATIENT: AtomicBool = AtomicBool::new(false);

/// How many asked for a slot and aren't done: with every slot held, how many wait.
pub fn count() -> usize {
    ASKED.load(Ordering::SeqCst)
}

/// One that asked, until it's done or given up on.
pub(super) struct Asked(());

impl Asked {
    pub(super) fn now() -> Self {
        ASKED.fetch_add(1, Ordering::SeqCst);
        Asked(())
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        ASKED.fetch_sub(1, Ordering::SeqCst);
    }
}

/// While it's held, whoever asks for a slot doesn't give up after [`super::WAIT`].
pub struct Patience(());

impl Patience {
    pub fn begin() -> Self {
        PATIENT.store(true, Ordering::SeqCst);
        Patience(())
    }
}

impl Drop for Patience {
    fn drop(&mut self) {
        PATIENT.store(false, Ordering::SeqCst);
    }
}

pub(super) fn is_patient() -> bool {
    PATIENT.load(Ordering::SeqCst)
}
