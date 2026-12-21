//! DFN3 loaded ahead of a call (instant join, tier 0; docs/plans/2026-12-20-fast-voice.md):
//! when client-core gets ready for a join with Strong, the model is set up then (about
//! 60 ms and 50 MB at peak, `dfn3.rs`) on its own thread ([`super::offload`]), which
//! waits parked, and the call's processor takes it ([`super::NoiseControl::load_dfn3`])
//! instead of starting with RNNoise while it loads. (tract's model can't move between
//! threads once set up, so it's the thread with the model in it that waits.)
//!
//! One model at most, kept while anyone holds a [`Preloaded`] and dropped with the last
//! one, unless a call took it first. A call that asks while it's still loading waits
//! for it (on the processor's loading thread, never the audio thread), so a join that
//! comes quickly doesn't load a second one.

use std::sync::{Condvar, Mutex, MutexGuard};

use super::clock;
use super::dfn3::Dfn3;
use super::offload::Offloaded;

/// The model calls take, started on its thread.
static DFN3: Slot<Offloaded> = Slot::new();

/// Loads DFN3 for the next call to take, unless it's loaded or loading already, and keeps
/// it until the returned guard (and any other) is dropped. Blocks while it loads: not on
/// an async worker.
pub(crate) fn dfn3() -> Preloaded<'static, Offloaded> {
    DFN3.preload(|| Offloaded::start(clock::system(), || Ok(Box::new(Dfn3::load()?))))
}

/// The model loaded ahead, if there is one (waiting for one that is loading), on its
/// thread and going by the system's clock. Blocks: not on the audio thread.
pub(crate) fn take() -> Option<Offloaded> {
    DFN3.take()
}

/// A model loaded ahead.
pub(crate) struct Slot<M> {
    inner: Mutex<Inner<M>>,
    /// Signalled when loading ends.
    loaded: Condvar,
}

struct Inner<M> {
    state: State<M>,
    /// [`Preloaded`]s alive.
    holders: usize,
    /// Calls waiting in [`Slot::take`] for a model being loaded.
    waiting: usize,
}

enum State<M> {
    Empty,
    Loading,
    Ready(M),
}

/// Keeps the model loaded ahead until dropped (with the last holder).
pub(crate) struct Preloaded<'a, M> {
    slot: &'a Slot<M>,
}

impl<M> Slot<M> {
    pub(crate) const fn new() -> Self {
        Slot {
            inner: Mutex::new(Inner {
                state: State::Empty,
                holders: 0,
                waiting: 0,
            }),
            loaded: Condvar::new(),
        }
    }

    /// Loads a model with `load` unless one is loaded or loading; returns once there is
    /// one (or loading failed: calls then load their own).
    pub(crate) fn preload(&self, load: impl FnOnce() -> Result<M, String>) -> Preloaded<'_, M> {
        let start = {
            let mut inner = self.lock();
            inner.holders += 1;
            let empty = matches!(inner.state, State::Empty);
            if empty {
                inner.state = State::Loading;
            }
            empty
        };
        let preloaded = Preloaded { slot: self };
        if start {
            let loaded = load();
            let unwanted = {
                let mut inner = self.lock();
                let wanted = inner.holders > 0 || inner.waiting > 0;
                let unwanted = match loaded {
                    Ok(model) if wanted => {
                        inner.state = State::Ready(model);
                        None
                    }
                    Ok(model) => {
                        inner.state = State::Empty;
                        Some(model)
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "DeepFilterNet3 didn't load ahead of the call");
                        inner.state = State::Empty;
                        None
                    }
                };
                self.loaded.notify_all();
                unwanted
            };
            drop(unwanted);
        }
        preloaded
    }

    /// The model, if one was loaded ahead (waiting while one loads).
    pub(crate) fn take(&self) -> Option<M> {
        let mut inner = self.lock();
        inner.waiting += 1;
        while matches!(inner.state, State::Loading) {
            inner = self.loaded.wait(inner).unwrap_or_else(|p| p.into_inner());
        }
        inner.waiting -= 1;
        match std::mem::replace(&mut inner.state, State::Empty) {
            State::Ready(model) => Some(model),
            other => {
                inner.state = other;
                None
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<M>> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl<M> Drop for Preloaded<'_, M> {
    fn drop(&mut self) {
        let unused = {
            let mut inner = self.slot.lock();
            inner.holders -= 1;
            // A call waiting for it takes it.
            if inner.holders > 0 || inner.waiting > 0 || !matches!(inner.state, State::Ready(_)) {
                return;
            }
            std::mem::replace(&mut inner.state, State::Empty)
        };
        // 50 MB freed outside the lock.
        drop(unused);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;
    use std::time::Duration;

    use super::*;

    /// A stand-in for the model that counts the ones alive.
    struct Model(Arc<AtomicU32>);

    impl Model {
        fn load(alive: &Arc<AtomicU32>) -> Result<Model, String> {
            alive.fetch_add(1, Ordering::SeqCst);
            Ok(Model(alive.clone()))
        }
    }

    impl Drop for Model {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_call_takes_the_model_loaded_ahead_once() {
        let (slot, alive) = (Slot::new(), Arc::new(AtomicU32::new(0)));
        let held = slot.preload(|| Model::load(&alive));
        let again = slot.preload(|| -> Result<Model, String> { unreachable!("loaded once") });
        assert_eq!(alive.load(Ordering::SeqCst), 1);
        let model = slot.take().expect("loaded ahead");
        assert!(slot.take().is_none(), "one call takes it");
        drop((held, again));
        assert_eq!(
            alive.load(Ordering::SeqCst),
            1,
            "the call keeps what it took"
        );
        drop(model);
        assert_eq!(alive.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_model_no_call_took_goes_with_the_last_holder() {
        let (slot, alive) = (Slot::new(), Arc::new(AtomicU32::new(0)));
        let first = slot.preload(|| Model::load(&alive));
        let second = slot.preload(|| Model::load(&alive));
        drop(first);
        assert_eq!(alive.load(Ordering::SeqCst), 1, "still held");
        drop(second);
        assert_eq!(alive.load(Ordering::SeqCst), 0, "50 MB back");
        assert!(slot.take().is_none());
        assert!(slot.take().is_none(), "nothing loaded meanwhile");
    }

    #[test]
    fn a_call_that_asks_while_it_loads_waits_for_it_instead_of_loading_another() {
        let slot: &'static Slot<Model> = Box::leak(Box::new(Slot::new()));
        let alive = Arc::new(AtomicU32::new(0));
        let loading = thread::spawn({
            let alive = alive.clone();
            move || {
                let held = slot.preload(|| {
                    thread::sleep(Duration::from_millis(100));
                    Model::load(&alive)
                });
                // Let go as soon as it's loaded, before the call took it.
                drop(held);
            }
        });
        while !matches!(slot.lock().state, State::Loading) {
            thread::yield_now();
        }
        let taken = slot.take();
        loading.join().unwrap();
        assert!(
            taken.is_some(),
            "waited for it, and it was kept for the call"
        );
        assert_eq!(alive.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_model_that_wont_load_leaves_calls_to_load_their_own() {
        let slot = Slot::<Model>::new();
        let held = slot.preload(|| Err("no model today".into()));
        assert!(slot.take().is_none());
        drop(held);
    }
}
