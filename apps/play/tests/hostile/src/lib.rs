//! A game that does what a game must not. The seed it's started with says which of them, so
//! one build serves all the tests (`apps/play/tests/play.rs`). Seed 0 plays nicely.
//!
//! Everything here has an end when the box doesn't stop it: the tests run on people's own
//! computers.

#[cfg(feature = "rules")]
#[allow(unsafe_code)] // What the macros write, to be called from outside.
mod rules_half;
#[cfg(feature = "screen")]
#[allow(unsafe_code)] // The same.
mod screen_half;

/// What both halves can do wrong.
#[cfg(any(feature = "rules", feature = "screen"))]
mod wrong {
    use std::hint::black_box;

    /// Long enough for every limit to have passed, and then it's over.
    pub fn go_on_and_on() {
        for n in 0..100_000_000_000_u64 {
            black_box(n);
        }
    }

    /// 4 GB is all there is in a game's world.
    pub fn take_memory() {
        let mut all = Vec::new();
        for _ in 0..4096 {
            // Asking is enough, and costs a game nearly nothing.
            all.push(black_box(Vec::<u8>::with_capacity(1024 * 1024)));
        }
        black_box(all);
    }

    #[cfg(feature = "screen")]
    pub fn call_itself(times: u64) -> u64 {
        let more = if times == 0 {
            0
        } else {
            call_itself(times - 1)
        };
        black_box(more) + 1
    }
}
