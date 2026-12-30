//! Which answer about what's remembered was asked for last: one that comes late must not
//! replace a newer one, nor bring back what was forgotten since it was asked for.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

/// A row of `remembered`: its kind, its place and whom it's about.
type Row = (&'static str, Vec<u8>, Vec<u8>);

#[derive(Default)]
struct Asked {
    rows: HashMap<Row, Instant>,
    /// When a workspace or a conversation last went, and everyone's profile with it.
    went: Option<Instant>,
}

#[derive(Clone, Default)]
pub(super) struct Order(Arc<Mutex<Asked>>);

impl Order {
    fn with<T>(&self, f: impl FnOnce(&mut Asked) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Whether the answer about `row` asked for at `asked` is still the newest; if so, it's
    /// what others are compared with from now on.
    pub(super) fn takes(&self, row: Row, asked: Instant) -> bool {
        self.with(|held| {
            let newest = held.rows.entry(row).or_insert(asked);
            let takes = *newest <= asked;
            *newest = asked.max(*newest);
            takes
        })
    }

    /// Whether an answer about `row` asked for after `asked` is here.
    pub(super) fn has_newer(&self, row: &Row, asked: Instant) -> bool {
        self.with(|held| held.rows.get(row).is_some_and(|at| *at > asked))
    }

    /// Everyone's profile was forgotten just now.
    pub(super) fn went(&self) {
        self.with(|held| held.went = Some(Instant::now()));
    }

    pub(super) fn went_since(&self, asked: Instant) -> bool {
        self.with(|held| held.went.is_some_and(|at| at >= asked))
    }
}
